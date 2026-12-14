//! vmangos stratholme boss_nerubenkan.cpp, boss_postmaster_malown.cpp and
//! boss_timmy_the_cruel.cpp callbacks outside UpdateAI.
use super::{eventai::mobility, place_temporary_summon, SummonLocation};
use crate::{encounter::dungeons::dialogue, game_creature_spawn, game_world_entity, world};
use lyracore_package_delta::packed_creature_spawn_guid;
use spacetimedb::ReducerContext;

pub(crate) mod anastari;

const MAP: u32 = 329;
const MALOWN: u32 = 11143;
const MALOWN_AGGRO: u32 = 6504;
const MALOWN_KILLED: u32 = 6530;
const GUARDSMAN: u32 = 10418;
const TIMMY: u32 = 10808;
const TIMMY_SPAWN: u32 = 6150;
// npc_crimson_guardsmanAI::m_bIsTimmySpawner: GetDBTableGUIDLow() == 54070.
const TIMMY_SPAWNER: u64 = packed_creature_spawn_guid(GUARDSMAN, 54070);
const TIMMY_AT: (f32, f32, f32, f32) = (3614.7, -3187.64, 131.406, 0.0);
const SCARAB_RADIUS: f32 = 10.0;
const SCARAB_LIFETIME_MS: u32 = 10000;

fn in_stratholme(unit: &crate::WorldEntity) -> bool {
    unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &crate::WorldEntity) {
    anastari::aggro(ctx, unit);
    if unit.entry == MALOWN && in_stratholme(unit) {
        dialogue::say_by_guid(ctx, unit.guid, MALOWN_AGGRO);
    }
}

/// KilledUnit: Malown speaks after any kill, not only a player's.
pub(crate) fn slay(ctx: &ReducerContext, killer_guid: u64) {
    if let Some(killer) = ctx.db.game_world_entity().guid().find(killer_guid) {
        if killer.entry == MALOWN && in_stratholme(&killer) && !killer.dead {
            dialogue::say(ctx, killer, MALOWN_KILLED);
        }
    }
}

fn spawner(source_guid: u64, entry: u32) -> bool {
    entry == GUARDSMAN && source_guid == TIMMY_SPAWNER
}

/// The guardsman of spawn 54070 brings Timmy out with a yell at its killer and leaves no corpse.
pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    anastari::reset(ctx, death.entry, death.creature_guid);
    if death.entry != GUARDSMAN || death.instance_id == 0 {
        return;
    }
    let Some(spawn) = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(death.creature_guid)
    else {
        return;
    };
    if spawn.map_id != MAP || !spawner(super::source_of(&spawn), death.entry) {
        return;
    }
    let Some(guardsman) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    let (x, y, z, orientation) = TIMMY_AT;
    match place_temporary_summon(
        ctx,
        &guardsman,
        TIMMY,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: mobility::SummonDespawn::Manual,
        },
    ) {
        Ok(timmy) => {
            if let Some(timmy) = ctx.db.game_world_entity().guid().find(timmy) {
                dialogue::say_to(ctx, timmy, TIMMY_SPAWN, death.killer_guid);
            }
        }
        Err(error) => spacetimedb::log::warn!("Stratholme could not summon Timmy: {error}"),
    }
    // DeleteLater removes the corpse once the death has been handled.
    if let Err(error) = mobility::force_despawn(ctx, death.creature_guid, 1) {
        spacetimedb::log::warn!("Timmy's guardsman: {error}");
    }
}

/// vmangos `addThreatDirectly` after `GetMap()->GetPlayer(guid)`.
pub(crate) fn restore_threat(ctx: &ReducerContext, caster: u64, target: u64, amount: i64) {
    let units = ctx.db.game_world_entity();
    let (Some(boss), Some(player)) = (units.guid().find(caster), units.guid().find(target)) else {
        return;
    };
    if player.is_player() && player.map_id == boss.map_id && player.instance_id == boss.instance_id
    {
        crate::threat::credit_threat(ctx, caster, target, amount);
    }
}

/// `DoSpawnCreature(entry, 10.0f, TEMPSUMMON_TIMED_DESPAWN_OUT_OF_COMBAT, 10000)` then
/// `AttackStart(victim)`, once per scarab.
pub(crate) fn raise_scarabs(
    ctx: &ReducerContext,
    caster: u64,
    entry: u32,
    count: u32,
    target: u64,
) {
    let Some(boss) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let at = world::position(ctx, &boss);
    for _ in 0..count {
        // Map::GetWalkRandomPosition samples the radius linearly, then the direction.
        let distance = SCARAB_RADIUS * ctx.random::<f32>();
        let angle = std::f32::consts::TAU * ctx.random::<f32>();
        let (x, y) = (at.x + distance * angle.cos(), at.y + distance * angle.sin());
        let location = SummonLocation {
            x,
            y,
            z: at.z,
            // GetAngle(x, y) + M_PI faces the summon back toward the boss.
            orientation: (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU),
            lifetime_ms: SCARAB_LIFETIME_MS,
            despawn: mobility::SummonDespawn::TimedOutOfCombat,
        };
        match place_temporary_summon(ctx, &boss, entry, location) {
            Ok(scarab) => {
                crate::threat::add_threat(ctx, scarab, target, 0);
                crate::combat::answer_creature_help(ctx, scarab, target);
            }
            Err(error) => spacetimedb::log::warn!("Nerub'enkan could not raise {entry}: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_guardsman_of_spawn_54070_brings_out_timmy() {
        assert!(spawner(packed_creature_spawn_guid(10418, 54070), 10418));
        assert!(!spawner(packed_creature_spawn_guid(10418, 54069), 10418));
        assert!(!spawner(packed_creature_spawn_guid(10418, 54070), 10808));
    }
}
