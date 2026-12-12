use lyracore_package_delta::packed_creature_spawn_guid;
use spacetimedb::{ReducerContext, TimeDuration};

use crate::{game_corpse_loot, game_gameobject, game_loot_roll};

use super::*;
use crate::{game_creature_spawn, game_creature_template, CreatureSpawn};

/// How long a dead creature's corpse stays before decay; respawn timing counts from its death.
pub(crate) const CREATURE_CORPSE_DECAY_MICROS: i64 = 60_000_000;

pub(crate) fn corpse_decay_micros(creature: &crate::WorldEntity) -> i64 {
    if creature.has_trait(lyracore_shared::constants::creature_traits::DESPAWNS_INSTANTLY) {
        0
    } else {
        CREATURE_CORPSE_DECAY_MICROS
    }
}

/// Removes a creature, pet or other owned unit from the world with every row kept for its life.
/// Every removal path calls this; `creature_teardown_architecture_test` names the rows it clears.
pub(crate) fn despawn_creature_entity(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_creature_spawn().guid().find(guid).is_none() {
        crate::items::vendor_stock::forget(ctx, guid);
    }
    // Combat and threat end before motion and entity state.
    crate::combat::disengage(ctx, guid);
    crate::threat::clear_taunt_lock(ctx, guid);
    crate::combat::clear_lethal_damage_floor(ctx, guid);
    crate::world::end_spells_before_leaving(ctx, guid);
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
    crate::loot::reap_corpse_loot_family(ctx, guid);
    crate::loot::forget_wielded_loot(ctx, guid);
    // Delete last; its Relay destroys the client object.
    crate::WorldEntity::delete(ctx, guid);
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
        if corpse_loot_is_open(ctx, guid) {
            continue;
        }

        let decay_micros = entities
            .guid()
            .find(guid)
            .map_or(CREATURE_CORPSE_DECAY_MICROS, |e| corpse_decay_micros(&e));
        crate::creatures::despawn_creature_entity(ctx, guid);
        if let Some(mut spawn) = spawns.guid().find(guid) {
            spawn.respawn_at = if spawn.respawn_secs == 0 && spawn.respawn_max_secs == 0 {
                now_ts
                    .checked_add(TimeDuration::from_micros(crate::combat::RESPAWN_MICROS))
                    .unwrap_or(now_ts)
            } else {
                let death_ts = spawn
                    .despawn_at
                    .checked_sub(TimeDuration::from_micros(decay_micros))
                    .unwrap_or(spawn.despawn_at);
                let delay_secs = spawn.respawn_delay_secs(ctx.random(), ctx.random());
                let armed = death_ts
                    .checked_add(TimeDuration::from_micros(i64::from(delay_secs) * 1_000_000))
                    .unwrap_or(now_ts);
                // Arm respawn in the future so decay cannot respawn the creature in this firing.
                if armed > now_ts {
                    armed
                } else {
                    now_ts
                }
            };
            spawn.despawn_at = crate::time::timer_never(ctx);
            // A pool place rolls here, at decay; its winner takes the respawn armed above.
            crate::creatures::population::reroll_dead_members_place(ctx, &mut spawn);
            spawns.guid().update(spawn);
        }
    }
    visited
}

pub(crate) fn pass_respawn(ctx: &ReducerContext) -> usize {
    let now_ts = crate::time::now(ctx);
    let entities = ctx.db.game_world_entity();
    let spawns = ctx.db.game_creature_spawn();
    let templates = ctx.db.game_creature_template();

    let mut visited = 0usize;
    const MAX_RESPAWNS_PER_TICK: usize = 256;
    let due: Vec<CreatureSpawn> = spawns
        .by_respawn_at()
        .filter(..=now_ts)
        .inspect(|_| visited += 1)
        // Leave blocked spawns due without letting them starve later rows.
        .filter(|spawn| crate::creatures::linking::can_spawn(ctx, spawn))
        .take(MAX_RESPAWNS_PER_TICK)
        .collect();
    let mut next_waypoint_id = None;
    for mut spawn in due {
        let guid = spawn.guid;
        if (spawn.instance_id == 0
            && lyracore_shared::instance::has_instance_population(spawn.map_id))
            || entities.guid().find(guid).is_some()
            || !crate::game_events::spawn_shows(ctx, source_of(&spawn))
        {
            spawn.respawn_at = crate::time::timer_never(ctx);
            spawns.guid().update(spawn);
            continue;
        }
        let Some(entry) = crate::creatures::population::entry_for_spawn(ctx, &spawn) else {
            spawn.respawn_at = crate::time::timer_never(ctx);
            spawns.guid().update(spawn);
            continue;
        };
        if spawn.source_guid == 0 && entry != spawn.entry {
            spawn.respawn_at = crate::time::timer_never(ctx);
            spawns.guid().update(spawn.clone());
            spawn.source_guid = guid;
            spawn.guid = packed_creature_spawn_guid(entry, guid as u32);
            spawn.entry = entry;
            if spawns.guid().find(spawn.guid).is_some() {
                continue;
            }
            if let Err(reason) =
                crate::instance::copy_spawn_waypoints(ctx, guid, spawn.guid, &mut next_waypoint_id)
            {
                spacetimedb::log::error!("creature source {guid} cannot copy its patrol: {reason}");
                continue;
            }
            spawns.insert(spawn.clone());
        }
        let guid = spawn.guid;
        crate::combat::clear_lethal_damage_floor(ctx, guid);
        crate::creatures::cancel_relay_runs_for_new_life(ctx, guid);
        // Advance and disarm the spawn before the new entity exposes this life.
        if let Some(mut s) = spawns.guid().find(guid) {
            s.respawn_at = crate::time::timer_never(ctx);
            s.life_seq = s.life_seq.saturating_add(1);
            spawns.guid().update(s);
        }
        if let Some(tmpl) = templates.entry().find(spawn.entry) {
            super::spawn::insert_creature_entity(
                ctx,
                build_creature_entity(ctx, &spawn, &tmpl, ctx.random(), spawn.instance_id),
            );
        }
    }
    visited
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

/// A hidden spawn and its copies leave through `despawn_creature_entity` with both timers off.
pub(crate) fn hide_spawn_for_events(ctx: &ReducerContext, source_guid: u64) -> usize {
    let spawns = ctx.db.game_creature_spawn();
    let entities = ctx.db.game_world_entity();
    let mut changed = 0;
    for mut spawn in spawn_and_copies(ctx, source_guid) {
        let in_world = entities.guid().find(spawn.guid).is_some();
        let timers_off = crate::time::is_never(ctx, spawn.respawn_at)
            && crate::time::is_never(ctx, spawn.despawn_at);
        if !in_world && timers_off {
            continue;
        }
        if in_world {
            crate::creatures::despawn_creature_entity(ctx, spawn.guid);
        }
        spawn.respawn_at = crate::time::timer_never(ctx);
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
        if entities.guid().find(spawn.guid).is_some()
            || instance_zero
            || !crate::time::is_never(ctx, spawn.respawn_at)
        {
            continue;
        }
        if spawn.instance_id == 0 {
            let Some(entry) = crate::creatures::population::entry_for_spawn(ctx, &spawn) else {
                continue;
            };
            if entry != spawn.entry && (spawn.source_guid != 0 || copied_entries.contains(&entry)) {
                continue;
            }
        }
        spawn.respawn_at = crate::time::now(ctx);
        spawns.guid().update(spawn);
        changed += 1;
    }
    changed
}

pub(crate) fn pass_gameobject_respawn(ctx: &ReducerContext) -> usize {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch() as u64;
    let mut visited = 0usize;
    let due: Vec<u64> = ctx
        .db
        .game_gameobject()
        .by_respawn_at()
        .filter(1..=now)
        .inspect(|_| visited += 1)
        .map(|g| g.guid)
        .collect();
    for guid in due {
        crate::gameobject::respawn_timer_elapsed(ctx, guid);
    }
    visited
}
