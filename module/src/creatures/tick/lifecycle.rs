use lyracore_package_delta::packed_creature_spawn_guid;
use spacetimedb::{ReducerContext, TimeDuration, Timestamp};

use crate::{game_corpse_loot, game_loot_roll};

use super::*;
use crate::creatures::patrol::{self, CreatureFormation, RESPAWN_TOGETHER};
use crate::creatures::rest::game_creature_event_mount;
use crate::creatures::stitches;
use crate::{game_creature_spawn, game_creature_template, CreatureSpawn};

/// How long a corpse lies. When its creature returns is `CreatureSpawn::respawn_at`.
#[table(accessor = game_creature_corpse_timer, name = "volatile_game_creature_corpse_timer")]
pub struct CreatureCorpseTimer {
    #[primary_key]
    pub creature_guid: u64,
    pub rank_secs: u32,
    pub base_secs: u32,
    pub died_at: Timestamp,
    pub decay_at: Timestamp,
    #[default(0i64)]
    pub public_skinning_micros: i64,
}
crate::outside_table_catalog!(game_creature_corpse_timer);

fn corpse_delay_secs(rank: u8) -> u32 {
    match rank {
        1 => 600,  // elite
        2 => 1200, // rare elite
        3 => 3600, // world boss
        4 => 900,  // rare
        _ => 300,
    }
}

fn after_ms(now: Timestamp, ms: i64) -> Timestamp {
    now.checked_add(TimeDuration::from_micros(ms * 1_000))
        .unwrap_or(now)
}

impl CreatureCorpseTimer {
    fn new(
        creature_guid: u64,
        now: Timestamp,
        rank_secs: u32,
        base_secs: u32,
        instant: bool,
    ) -> Self {
        let decay_ms = if instant {
            1
        } else {
            i64::from(rank_secs) * 1_000
        };
        Self {
            creature_guid,
            rank_secs,
            base_secs,
            died_at: now,
            decay_at: after_ms(now, decay_ms),
            public_skinning_micros: after_ms(now, 5000).to_micros_since_unix_epoch(),
        }
    }

    pub(crate) fn restart_skinning_timer(&mut self, now: Timestamp) {
        self.public_skinning_micros = after_ms(now, 5000).to_micros_since_unix_epoch();
    }

    // Creature::AllLootRemovedFromCorpse with Rate.Corpse.Decay.Looted = 0.
    fn loot(&mut self, now: Timestamp, respawn_at: Timestamp, skinned: bool) {
        let delay_ms = i64::from(self.base_secs) * 1_000 / 3;
        let looted = after_ms(now, delay_ms);
        self.decay_at = if skinned || respawn_at < now {
            now
        } else if self.base_secs > self.rank_secs {
            looted
        } else {
            self.decay_at.min(looted)
        };
    }

    /// When a summon without a spawn row is due again.
    pub(crate) fn summon_respawn_at(&self) -> Timestamp {
        after_ms(self.died_at, i64::from(self.base_secs) * 1_000)
    }
}

pub(crate) fn arm_corpse(ctx: &ReducerContext, creature: &WorldEntity) {
    super::critter::forget(ctx, creature.guid);
    let now = crate::time::now(ctx);
    let rank = ctx
        .db
        .game_creature_template()
        .entry()
        .find(creature.entry)
        .map_or(0, |t| t.rank);
    // Creature defaults to a 25-second respawn delay until a spawn or script overrides it.
    let (rank_secs, base_secs) = match creature.entry {
        7997 => (10, 25),                  // Captured Sprite Darter
        16230 | 16382 | 16394 => (10, 25), // Cultist Engineer and Pallid Horror
        entry if stitches::is_watchman(ctx, creature.guid, entry) => stitches::WATCHMAN_DELAYS_SECS,
        _ if crate::creatures::gothik_adds::is_add(ctx, creature) => {
            (crate::creatures::gothik_adds::CORPSE_SECS, 25)
        }
        _ => (corpse_delay_secs(rank), 25),
    };
    let summon_delay = crate::creatures::eventai::mobility::begin_corpse(ctx, creature.guid);
    let base_secs = if base_secs == 25 {
        summon_delay.unwrap_or(base_secs)
    } else {
        base_secs
    };
    let mut timer = CreatureCorpseTimer::new(
        creature.guid,
        now,
        rank_secs,
        base_secs,
        creature.has_trait(lyracore_shared::constants::creature_traits::DESPAWNS_INSTANTLY),
    );
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(creature.guid) {
        let (base, adjusted) = spawn.respawn_delays(ctx.random(), ctx.random());
        let adjusted =
            spawn.population_delay(adjusted, || crate::native::vendor_session_population(ctx));
        let adjusted = crate::encounter::ruins::respawn_seconds(ctx, creature).unwrap_or(adjusted);
        let adjusted = if creature.entry == 7956 { 10 } else { adjusted };
        timer.base_secs = base;
        spawn.respawn_at =
            if spawn.map_id == 30 && crate::creatures::alterac_command::warmaster(spawn.entry) {
                crate::time::timer_never(ctx)
            } else {
                after_ms(now, i64::from(adjusted) * 1_000)
            };
        spawn.despawn_at = timer.decay_at.min(spawn.respawn_at);
        spawns.guid().update(spawn);
    }
    let timers = ctx.db.game_creature_corpse_timer();
    timers.creature_guid().delete(creature.guid);
    timers.insert(timer);
}

/// Ends the death of a creature that stands up again where it fell.
pub(crate) fn cancel_corpse(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_creature_corpse_timer()
        .creature_guid()
        .delete(guid);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(guid) {
        spawn.respawn_at = crate::time::timer_never(ctx);
        spawn.despawn_at = spawn.respawn_at;
        spawns.guid().update(spawn);
    }
}

pub(crate) fn corpse_looted(ctx: &ReducerContext, guid: u64) {
    let timers = ctx.db.game_creature_corpse_timer();
    let Some(mut timer) = timers.creature_guid().find(guid) else {
        return;
    };
    let Some(corpse) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if !corpse.dead
        || !crate::loot::corpse_is_looted(ctx, guid, corpse.money)
        || (!corpse.skinned && !crate::professions::skinning_rows(ctx, corpse.entry).is_empty())
    {
        return;
    }
    let now = crate::time::now(ctx);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(guid) {
        timer.loot(now, spawn.respawn_at, corpse.skinned);
        spawn.despawn_at = timer.decay_at.min(spawn.respawn_at);
        spawns.guid().update(spawn);
    } else {
        timer.loot(now, timer.summon_respawn_at(), corpse.skinned);
        crate::creatures::eventai::mobility::corpse_changed(ctx, guid);
    }
    timers.creature_guid().update(timer);
}

pub(crate) fn corpse_remaining_ms(ctx: &ReducerContext, guid: u64) -> u32 {
    ctx.db
        .game_creature_corpse_timer()
        .creature_guid()
        .find(guid)
        .map_or(0, |timer| {
            let remaining = timer.decay_at.to_micros_since_unix_epoch()
                - crate::time::now(ctx).to_micros_since_unix_epoch();
            (remaining.max(0) / 1_000) as u32
        })
}

/// Removes a creature, pet or other owned unit from the world with every row kept for its life.
/// Every removal path calls this; `creature_teardown_architecture_test` names the rows it clears.
pub(crate) fn despawn_creature_entity(ctx: &ReducerContext, guid: u64) {
    use crate::areatrigger::named::timed::game_murloc_wave;
    use crate::encounter::dungeons::uldaman::game_uldaman_timer;
    // Waking writes the rows of a life, so it comes before the code that clears them.
    crate::creatures::patrol_sleep::awake_unit(ctx, guid);
    ctx.db.game_murloc_wave().creature_guid().delete(guid);
    ctx.db.game_uldaman_timer().actor().delete(guid);
    crate::creatures::aq_actors::corpse_removed(ctx, guid);
    // Timed expiry removes its schedule first and sends this packet itself.
    if super::super::eventai::mobility::totem_slot(ctx, guid).is_some() {
        crate::native::object::totem_despawn_anim(ctx, guid);
    }
    crate::instance::stratholme::residents::forget(ctx, guid);
    crate::creatures::u2_b::forget(ctx, guid);
    crate::creatures::demetria::forget(ctx, guid);
    crate::creatures::gizelton::forget(ctx, guid);
    crate::creatures::affray::forget(ctx, guid);
    crate::creatures::darkshore_follow::forget(ctx, guid);
    crate::creatures::darters::forget(ctx, guid);
    crate::creatures::kernobee::forget(ctx, guid);
    crate::creatures::obsidion::forget(ctx, guid);
    crate::creatures::piznik::forget(ctx, guid);
    super::critter::forget(ctx, guid);
    crate::creatures::onyxia::forget(ctx, guid);
    crate::creatures::ouro::forget(ctx, guid);
    crate::encounter::dungeons::naxxramas::sapphiron::forget_blizzard(ctx, guid);
    crate::creatures::blackwing::forget(ctx, guid);
    crate::creatures::brood_afflictions::forget(ctx, guid);
    crate::creatures::nefarian::forget(ctx, guid);
    crate::creatures::doan::forget(ctx, guid);
    crate::creatures::vekniss::forget(ctx, guid);
    crate::creatures::aq_actors::forget(ctx, guid);
    crate::creatures::u2_e::forget(ctx, guid);
    crate::creatures::willey::forget(ctx, guid);
    crate::creatures::maleki::forget(ctx, guid);
    crate::creatures::naxx_hazards::forget(ctx, guid);
    crate::encounter::dungeons::zulgurub::jeklik::forget(ctx, guid);
    crate::encounter::foulweald::forget(ctx, guid);
    crate::creatures::silithus::forget(ctx, guid);
    crate::encounter::krug::forget(ctx, guid);
    crate::encounter::sylvanas::forget(ctx, guid);
    crate::creatures::bat_rider::forget(ctx, guid);
    crate::creatures::smite::forget(ctx, guid);
    crate::creatures::dathrohan::forget(ctx, guid);
    crate::creatures::simone::forget(ctx, guid);
    crate::creatures::cleaner::forget(ctx, guid);
    crate::native::movement_orders::forget_creature_counter(ctx, guid);
    crate::creatures::solenor::forget(ctx, guid);
    crate::creatures::spirit_shade::forget(ctx, guid);
    crate::creatures::battle_standards::forget(ctx, guid);
    crate::creatures::clockwork::forget(ctx, guid);
    crate::creatures::dark_touched::forget(ctx, guid);
    crate::creatures::minion_casts::forget(ctx, guid);
    crate::creatures::training_dummy::forget(ctx, guid);
    crate::creatures::plugger::forget(ctx, guid);
    crate::creatures::wyrmthalak::forget(ctx, guid);
    crate::creatures::shahram::forget(ctx, guid);
    crate::creatures::triage::forget(ctx, guid);
    crate::creatures::havenfire::forget(ctx, guid);
    crate::creatures::venoxis::forget(ctx, guid);
    crate::creatures::unbagwa::forget(ctx, guid);
    crate::creatures::quest_releases::forget(ctx, guid);
    crate::creatures::u2_d::forget(ctx, guid);
    crate::creatures::faulk::forget(ctx, guid);
    crate::creatures::vaelastrasz::forget(ctx, guid);
    crate::instance::molten_core::core_hound::forget(ctx, guid);
    crate::encounter::dungeons::temple::forget(ctx, guid);
    crate::encounter::dungeons::scholomance::forget(ctx, guid);
    if ctx.db.game_creature_spawn().guid().find(guid).is_none() {
        crate::items::vendor_stock::forget(ctx, guid);
    }
    // Combat and threat end before motion and entity state.
    crate::creatures::totem::forget(ctx, guid);
    crate::combat::disengage(ctx, guid);
    crate::threat::clear_taunt_lock(ctx, guid);
    crate::combat::clear_lethal_damage_floor(ctx, guid);
    crate::loot::tag::reset_damage(ctx, guid);
    crate::world::end_spells_before_leaving(ctx, guid, false);
    // vmangos `Unit::CleanupsBeforeDelete`: every Aura the unit holds goes.
    crate::spell::shed_auras(ctx, crate::spell::auras_on(ctx, guid).collect());
    crate::creatures::cancel_relay_runs_for_source(ctx, guid);
    crate::creatures::reset_creature_lifecycle(ctx, guid);
    crate::creatures::drop_summon_expiry(ctx, guid);
    crate::creatures::clear_gossip_menu_override(ctx, guid);
    crate::creatures::clear_live_pet_kind(ctx, guid);
    crate::creatures::pet_spell::stop_autocast(ctx, guid);
    crate::loot::tag::clear(ctx, guid);
    ctx.db.game_creature_spline().guid().delete(guid);
    crate::encounter::forget_equipment(ctx, guid);
    ctx.db
        .game_creature_corpse_timer()
        .creature_guid()
        .delete(guid);
    ctx.db
        .game_creature_event_mount()
        .creature_guid()
        .delete(guid);
    crate::loot::reap_corpse_loot_family(ctx, guid);
    crate::loot::forget_wielded_loot(ctx, guid);
    // Delete last; its Relay destroys the client object.
    crate::WorldEntity::delete(ctx, guid);
    crate::creatures::festival::removed(ctx, guid);
}

/// Whether a corpse holds loot a Character still waits on: an open Loot Roll or a withheld item.
pub(crate) fn corpse_loot_is_open(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_loot_roll()
        .by_corpse()
        .filter(&guid)
        .any(|r| !r.resolved)
        || ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(&guid)
            .any(|l| l.withheld)
}

pub(crate) fn pass_decay(ctx: &ReducerContext) -> usize {
    let now_ts = crate::time::now(ctx);
    let entities = ctx.db.game_world_entity();
    let spawns = ctx.db.game_creature_spawn();

    let mut visited = 0usize;
    let decaying: Vec<u64> = spawns
        .by_despawn_at()
        .filter(..=now_ts)
        .inspect(|_| visited += 1)
        .filter(|s| {
            entities
                .guid()
                .find(s.guid)
                .map(|e| e.dead)
                .unwrap_or(false)
        })
        .map(|s| s.guid)
        .collect();

    if !decaying.is_empty() {
        crate::loot::sweep_loot_rolls(ctx);
    }
    for guid in decaying {
        // A previous decay can retire the whole pack, including this corpse.
        if !entities.guid().find(guid).is_some_and(|entity| entity.dead)
            || corpse_loot_is_open(ctx, guid)
        {
            continue;
        }

        remove_corpse(ctx, guid);
    }
    visited
}

/// The respawn armed at the death stands.
pub(crate) fn remove_corpse(ctx: &ReducerContext, guid: u64) {
    despawn_creature_entity(ctx, guid);
    if let Some(spawn) = ctx.db.game_creature_spawn().guid().find(guid) {
        corpse_gone(ctx, spawn);
    }
}

fn corpse_gone(ctx: &ReducerContext, mut spawn: CreatureSpawn) {
    spawn.despawn_at = crate::time::timer_never(ctx);
    // A pool place rolls here, at decay; its winner takes that respawn.
    crate::creatures::population::reroll_dead_members_place(ctx, &mut spawn);
    ctx.db.game_creature_spawn().guid().update(spawn);
}

/// CreatureGroup::OnLeaveCombat includes a living original leader drawn into a shared evade.
pub(crate) fn respawn_on_evade(ctx: &ReducerContext, member: &WorldEntity) {
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(member.guid) else {
        return;
    };
    let guards = crate::creatures::u2_c::returning_guards(ctx, source_of(&spawn));
    if !guards.is_empty() {
        respawn_peers(ctx, &spawn, guards, &mut None);
    }
    let Some(slot) = patrol::slot(ctx, spawn.guid) else {
        return;
    };
    if slot.respawn_on_evade(|| patrol::living_peer(ctx, member, slot.leader_guid).is_some()) {
        respawn_group(ctx, &spawn, &slot, &mut None);
    }
}

fn respawn_group(
    ctx: &ReducerContext,
    member: &CreatureSpawn,
    slot: &CreatureFormation,
    next_waypoint_id: &mut Option<u64>,
) {
    let peers = patrol::members(ctx, member.instance_id, slot.leader_guid)
        .into_iter()
        .map(|row| row.source_guid);
    respawn_peers(ctx, member, slot.ordered_peers(peers), next_waypoint_id);
}

fn respawn_peers(
    ctx: &ReducerContext,
    member: &CreatureSpawn,
    sources: Vec<u64>,
    next_waypoint_id: &mut Option<u64>,
) {
    let now = crate::time::now(ctx);
    let spawns = ctx.db.game_creature_spawn();
    for source in sources {
        for mut peer in spawn_and_copies(ctx, source) {
            // BattleGround::CanBeSpawned: a hidden copy has its respawn off.
            if peer.map_id != member.map_id
                || peer.instance_id != member.instance_id
                || peer.guid == member.guid
                || !peer.respawn_pending(ctx)
            {
                continue;
            }
            if let Some(unit) = ctx.db.game_world_entity().guid().find(peer.guid) {
                if !unit.dead {
                    continue;
                }
                peer.respawn_at = now;
                if corpse_loot_is_open(ctx, peer.guid) {
                    peer.despawn_at = now;
                    spawns.guid().update(peer);
                    continue;
                }
                despawn_creature_entity(ctx, peer.guid);
                peer.despawn_at = crate::time::timer_never(ctx);
                crate::creatures::population::reroll_dead_members_place(ctx, &mut peer);
                if crate::time::is_never(ctx, peer.respawn_at) {
                    spawns.guid().update(peer);
                    continue;
                }
            }
            peer.respawn_at = now;
            spawns.guid().update(peer.clone());
            if crate::creatures::linking::can_spawn(ctx, &peer) {
                // A forced return never starts another round of group respawns.
                let _ = respawn(ctx, peer, next_waypoint_id, true);
            }
        }
    }
}

fn place_in_formation(ctx: &ReducerContext, spawn: &mut CreatureSpawn) {
    use crate::creatures::cycle::{formation_slot, Point};
    let Some(slot) = patrol::slot(ctx, spawn.guid)
        .filter(|slot| slot.respawn_in_formation && slot.source_guid != slot.leader_guid)
    else {
        return;
    };
    let Some(leader) = spawn_and_copies(ctx, slot.leader_guid)
        .into_iter()
        .find(|s| s.map_id == spawn.map_id && s.instance_id == spawn.instance_id)
    else {
        return;
    };
    let mut origin = Point {
        x: leader.x,
        y: leader.y,
        z: leader.z,
    };
    let mut heading = leader.orientation;
    if let Some(unit) = ctx.db.game_world_entity().guid().find(leader.guid) {
        let pos = crate::world::position(ctx, &unit);
        heading = pos.orientation;
        if !unit.dead {
            origin = Point {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            };
        }
    }
    let at = formation_slot(origin, heading, slot.distance, slot.angle);
    spawn.x = at.x;
    spawn.y = at.y;
    spawn.z = crate::terrain::snap_z(ctx, spawn.map_id, spawn.instance_id, at.x, at.y, at.z);
    spawn.orientation =
        (heading + slot.angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU);
}

pub(crate) fn pass_respawn(ctx: &ReducerContext) -> usize {
    let now_ts = crate::time::now(ctx);
    let entities = ctx.db.game_world_entity();
    let spawns = ctx.db.game_creature_spawn();
    let mut visited = 0usize;
    const MAX_RESPAWNS_PER_TICK: usize = 256;
    let due: Vec<CreatureSpawn> = spawns
        .by_respawn_at()
        .filter(..=now_ts)
        .inspect(|_| visited += 1)
        // Loot can hold a corpse past its respawn; the decay pass removes it first.
        .filter(|spawn| {
            !entities
                .guid()
                .find(spawn.guid)
                .is_some_and(|unit| unit.dead)
        })
        // Leave blocked spawns due without letting them starve later rows.
        .filter(|spawn| crate::creatures::linking::can_spawn(ctx, spawn))
        .take(MAX_RESPAWNS_PER_TICK)
        .collect();
    if due.len() == MAX_RESPAWNS_PER_TICK {
        // More creatures wait, as after an import. A dozing Shard would bring them up too slowly.
        crate::doze::wake(ctx);
    }
    let mut next_waypoint_id = None;
    for spawn in due {
        let Some(spawn) = respawn(ctx, spawn, &mut next_waypoint_id, false) else {
            continue;
        };
        if let Some(slot) =
            patrol::slot(ctx, spawn.guid).filter(|slot| slot.options & RESPAWN_TOGETHER != 0)
        {
            respawn_group(ctx, &spawn, &slot, &mut next_waypoint_id);
        }
    }
    visited
}

/// Map::LoadCreatureSpawn keeps an existing object (even a corpse) and its timers.
/// The local spawn catalogue represents the map's resident grids.
pub(crate) fn load_creature(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    guid: u64,
    with_group: bool,
) -> Result<(), String> {
    let load = |source| {
        let spawn = spawn_and_copies(ctx, source)
            .into_iter()
            .filter(|s| s.map_id == map && s.instance_id == instance)
            .max_by_key(|s| ctx.db.game_world_entity().guid().find(s.guid).is_some())?;
        if ctx.db.game_world_entity().guid().find(spawn.guid).is_some()
            || spawn.respawn_pending(ctx)
        {
            return Some(spawn);
        }
        if !crate::creatures::linking::can_spawn(ctx, &spawn) {
            let mut waiting = spawn.clone();
            waiting.respawn_at = crate::time::now(ctx);
            ctx.db.game_creature_spawn().guid().update(waiting);
            return Some(spawn);
        }
        respawn(ctx, spawn, &mut None, false)
    };
    let actor =
        load(guid).ok_or_else(|| format!("cannot load creature spawn {guid} on map {map}"))?;
    if with_group {
        if let Some(slot) = patrol::slot(ctx, actor.guid) {
            for member in patrol::members(ctx, instance, slot.leader_guid) {
                if member.source_guid != slot.leader_guid && member.source_guid != slot.source_guid
                {
                    let _ = load(member.source_guid);
                }
            }
            if slot.options & RESPAWN_TOGETHER != 0
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(actor.guid)
                    .is_some_and(|unit| !unit.dead && unit.health > 0)
            {
                respawn_group(ctx, &actor, &slot, &mut None);
            }
        }
    }
    Ok(())
}

/// A dialogue actor can still have a corpse or have already decayed.
pub(crate) fn restore_actor(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_world_entity().guid().find(guid).is_some() {
        respawn_corpse(ctx, guid);
    } else {
        let _ = start_new_life(ctx, guid, false);
    }
}

/// Scripted immediate respawns share the same teardown and life counter as timed ones.
pub(crate) fn respawn_corpse(ctx: &ReducerContext, guid: u64) {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|unit| unit.dead)
        && ctx.db.game_creature_spawn().guid().find(guid).is_some()
    {
        despawn_creature_entity(ctx, guid);
        let _ = start_new_life(ctx, guid, false);
    }
}

/// Whether something other than its own timer keeps the spawn empty.
fn held_back(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    (spawn.instance_id == 0 && lyracore_shared::instance::has_instance_population(spawn.map_id))
        || !crate::game_events::spawn_shows(ctx, source_of(spawn))
        || crate::battleground::blocks_respawn(ctx, spawn)
        || crate::instance::blackwing_lair::blocks_respawn(ctx, spawn)
        || crate::instance::molten_core::blocks_respawn(ctx, spawn)
        || crate::encounter::dungeons::hidden(ctx, spawn)
}

/// Puts back every creature of the open world that a restart took, and returns how many. A spawn
/// row with a respawn time belongs to a creature that was dead, and the respawn pass brings that
/// one back when it is due. Runs have no spawn rows here, because a restart unloads them.
pub(crate) fn place_all(ctx: &ReducerContext) -> usize {
    let spawns = ctx.db.game_creature_spawn();
    for spawn in spawns.by_instance().filter(0u64).collect::<Vec<_>>() {
        if !crate::time::is_never(ctx, spawn.despawn_at) {
            corpse_gone(ctx, spawn);
        }
    }
    // Neighbours share the collision geometry that a placing loads.
    let mut places: Vec<_> = spawns
        .by_instance()
        .filter(0u64)
        .filter(|spawn| crate::time::is_never(ctx, spawn.respawn_at))
        .map(|spawn| {
            let cell = [spawn.x, spawn.y].map(lyracore_shared::terrain::cell_index);
            (spawn.map_id, cell, spawn.guid)
        })
        .collect();
    places.sort_unstable();
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| {
            crate::creatures::eventai::with_definition_cache(|| {
                places
                    .into_iter()
                    // The readers of the new unit share one read of its row, as in a tick.
                    .filter(|&(_, _, guid)| crate::pass::run(ctx, || place(ctx, guid)))
                    .count()
            })
        })
    })
}

/// The creature keeps the life number of its spawn, because no row that names a life is left.
fn place(ctx: &ReducerContext, guid: u64) -> bool {
    let spawns = ctx.db.game_creature_spawn();
    let Some(mut spawn) = spawns.guid().find(guid) else {
        return false;
    };
    let disabled = lyracore_shared::constants::creature_spawn_flags::DISABLED;
    if spawn.spawn_flags & disabled != 0
        || held_back(ctx, &spawn)
        // Another row of the same source holds the entry that the population chose.
        || crate::creatures::population::entry_for_spawn(ctx, &spawn) != Some(spawn.entry)
    {
        return false;
    }
    if !crate::creatures::linking::can_spawn(ctx, &spawn) {
        spawn.respawn_at = crate::time::now(ctx);
        spawns.guid().update(spawn);
        return false;
    }
    let Some(template) = ctx.db.game_creature_template().entry().find(spawn.entry) else {
        return false;
    };
    super::spawn::try_insert_creature_entity(
        ctx,
        build_creature_entity(ctx, &spawn, &template, ctx.random(), 0),
    )
}

fn respawn(
    ctx: &ReducerContext,
    mut spawn: CreatureSpawn,
    next_waypoint_id: &mut Option<u64>,
    forced: bool,
) -> Option<CreatureSpawn> {
    let entities = ctx.db.game_world_entity();
    let spawns = ctx.db.game_creature_spawn();
    let guid = spawn.guid;
    if entities.guid().find(guid).is_some() || held_back(ctx, &spawn) {
        spawn.respawn_at = crate::time::timer_never(ctx);
        spawns.guid().update(spawn);
        return None;
    }
    let Some(entry) = crate::creatures::population::entry_for_spawn(ctx, &spawn) else {
        spawn.respawn_at = crate::time::timer_never(ctx);
        spawns.guid().update(spawn);
        return None;
    };
    if spawn.source_guid == 0 && entry != spawn.entry {
        spawn.respawn_at = crate::time::timer_never(ctx);
        spawns.guid().update(spawn.clone());
        spawn.source_guid = guid;
        spawn.guid = packed_creature_spawn_guid(entry, guid as u32);
        spawn.entry = entry;
        if spawns.guid().find(spawn.guid).is_some() {
            return None;
        }
        if let Err(reason) =
            crate::instance::copy_spawn_waypoints(ctx, guid, spawn.guid, next_waypoint_id)
        {
            spacetimedb::log::error!("creature source {guid} cannot copy its patrol: {reason}");
            return None;
        }
        spawns.insert(spawn.clone());
    }
    start_new_life(ctx, spawn.guid, forced)
}

fn start_new_life(ctx: &ReducerContext, guid: u64, forced: bool) -> Option<CreatureSpawn> {
    crate::combat::clear_lethal_damage_floor(ctx, guid);
    crate::creatures::cancel_relay_arrivals(ctx, guid);
    let spawns = ctx.db.game_creature_spawn();
    let mut spawn = spawns.guid().find(guid)?;
    spawn.despawn_at = crate::time::timer_never(ctx);
    spawn.respawn_at = crate::time::timer_never(ctx);
    spawn.life_seq = spawn.life_seq.saturating_add(1);
    let mut spawn = spawns.guid().update(spawn);
    let tmpl = ctx.db.game_creature_template().entry().find(spawn.entry)?;
    if forced {
        // Only change the pose of this life, never the authored spawn.
        place_in_formation(ctx, &mut spawn);
    }
    super::spawn::try_insert_creature_entity(
        ctx,
        build_creature_entity(ctx, &spawn, &tmpl, ctx.random(), spawn.instance_id),
    )
    .then_some(spawn)
}

/// The open-world spawn a population or Instance copy stands for, or the spawn itself.
pub(crate) fn source_of(spawn: &CreatureSpawn) -> u64 {
    if spawn.source_guid == 0 {
        spawn.guid
    } else {
        spawn.source_guid
    }
}

fn spawn_and_copies(ctx: &ReducerContext, source_guid: u64) -> Vec<CreatureSpawn> {
    let spawns = ctx.db.game_creature_spawn();
    spawns
        .guid()
        .find(source_guid)
        .into_iter()
        .chain(spawns.by_source_guid().filter(source_guid))
        .collect()
}

/// Shows or hides the spawn `source_guid` and its copies as its Game Events decide, and moves its
/// pool's places with it. Returns the spawn rows it changed.
pub(crate) fn show_spawn_for_events(ctx: &ReducerContext, source_guid: u64, shows: bool) -> usize {
    if !shows {
        return hide_spawn_for_events(ctx, source_guid)
            + crate::creatures::population::follow_events(ctx, source_guid, false);
    }
    // A returned member can win an empty place before its own rows are armed.
    crate::creatures::population::follow_events(ctx, source_guid, true)
        + arm_shown_spawn(ctx, source_guid)
}

/// A stopped pool keeps its dead members' respawn times across event starts.
pub(crate) fn hide_spawn_for_events(ctx: &ReducerContext, source_guid: u64) -> usize {
    let spawns = ctx.db.game_creature_spawn();
    let entities = ctx.db.game_world_entity();
    let keep_respawn = crate::creatures::population::is_pool_member(ctx, source_guid)
        && crate::game_events::pool_event_stopped(ctx, source_guid);
    let mut changed = 0;
    for mut spawn in spawn_and_copies(ctx, source_guid) {
        let in_world = entities.guid().find(spawn.guid).is_some();
        let timers_off = crate::time::is_never(ctx, spawn.respawn_at)
            && crate::time::is_never(ctx, spawn.despawn_at);
        if !in_world && timers_off {
            continue;
        }
        let respawn_at = if keep_respawn {
            spawn.respawn_at
        } else {
            crate::time::timer_never(ctx)
        };
        if in_world {
            crate::creatures::despawn_creature_entity(ctx, spawn.guid);
        }
        spawn.respawn_at = respawn_at;
        spawn.despawn_at = crate::time::timer_never(ctx);
        spawns.guid().update(spawn);
        changed += 1;
    }
    changed
}

/// A shown spawn whose respawn is off respawns on the next pass, unless its population leaves it
/// out or another of its open-world rows holds the entry its population chose.
fn arm_shown_spawn(ctx: &ReducerContext, source_guid: u64) -> usize {
    let spawns = ctx.db.game_creature_spawn();
    let entities = ctx.db.game_world_entity();
    let rows = spawn_and_copies(ctx, source_guid);
    let copied_entries: Vec<u32> = rows
        .iter()
        .filter(|spawn| spawn.source_guid == source_guid && spawn.instance_id == 0)
        .map(|spawn| spawn.entry)
        .collect();
    let mut changed = 0;
    for mut spawn in rows {
        let instance_zero = spawn.instance_id == 0
            && lyracore_shared::instance::has_instance_population(spawn.map_id);
        if entities.guid().find(spawn.guid).is_some() || instance_zero {
            continue;
        }
        let Some(entry) = crate::creatures::population::entry_for_spawn(ctx, &spawn) else {
            continue;
        };
        if entry != spawn.entry && (spawn.source_guid != 0 || copied_entries.contains(&entry)) {
            continue;
        }
        // Even a pool with no living members must reserve its places now.
        if !crate::time::is_never(ctx, spawn.respawn_at) {
            continue;
        }
        spawn.respawn_at = crate::time::now(ctx);
        spawns.guid().update(spawn);
        changed += 1;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: i64) -> Timestamp {
        after_ms(Timestamp::UNIX_EPOCH, ms)
    }

    fn normal(base_secs: u32) -> CreatureCorpseTimer {
        CreatureCorpseTimer::new(1, at(0), 300, base_secs, false)
    }

    #[test]
    fn skinning_opens_five_seconds_after_death_and_restarts_on_last_loot() {
        let mut corpse = normal(60);
        assert_eq!(corpse.public_skinning_micros, 5_000_000);
        corpse.restart_skinning_timer(at(8000));
        assert_eq!(corpse.public_skinning_micros, 13_000_000);
        assert_eq!(corpse.decay_at, at(300_000));
    }

    #[test]
    fn stitches_watchman_decays_in_an_hour_and_loot_uses_a_week() {
        let (corpse, respawn) = stitches::WATCHMAN_DELAYS_SECS;
        let mut timer = CreatureCorpseTimer::new(1, at(5000), corpse, respawn, false);
        assert_eq!(timer.decay_at, at(3_605_000));
        assert_eq!(timer.summon_respawn_at(), at(604_805_000));
        timer.loot(at(60_000), at(604_805_000), false);
        assert_eq!(timer.decay_at, at(201_660_000));
    }

    #[test]
    fn corpse_lifetime_follows_creature_rank() {
        assert_eq!(
            [0, 1, 2, 3, 4, 255].map(corpse_delay_secs),
            [300, 600, 1200, 3600, 900, 300]
        );
    }

    #[test]
    fn a_looted_corpse_uses_the_base_delay_in_whole_milliseconds() {
        let mut timer = normal(181);
        timer.loot(at(10_000), at(199_000), false);
        assert_eq!(timer.decay_at, at(70_333));
    }

    #[test]
    fn only_a_long_respawn_can_extend_the_remaining_corpse_time() {
        let mut short = normal(300);
        short.loot(at(290_000), at(300_000), false);
        assert_eq!(short.decay_at, at(300_000));
        let mut long = normal(600);
        long.loot(at(290_000), at(600_000), false);
        assert_eq!(long.decay_at, at(490_000));
        long.loot(at(300_000), at(600_000), true);
        assert_eq!(long.decay_at, at(300_000));
        let mut overdue = normal(60);
        overdue.loot(at(61_000), at(60_000), false);
        assert_eq!(overdue.decay_at, at(61_000));
    }
}
