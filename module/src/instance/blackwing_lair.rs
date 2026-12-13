//! vmangos d9173eca blackwing_lair.h and instance_blackwing_lair.cpp.
//! Bit positions are the persisted TYPE_* encounter numbers.

use spacetimedb::ReducerContext;

use super::{game_creature_spawn, game_gameobject, game_instance, live_instance_for};
use crate::{CreatureSpawn, GameObject, WorldEntity};

const MAP: u32 = 469;
const EGG: u32 = 177807;
const ORB: u32 = 177808;
const EGGS_COUNT: usize = 30;
const ENTRANCE: u32 = 176964;
const RAZORGORE: u8 = 1;
const VAELASTRASZ: u8 = 1 << 1;
const LASHLAYER: u8 = 1 << 2;
const FIREMAW: u8 = 1 << 3;
const EBONROC: u8 = 1 << 4;
const FLAMEGOR: u8 = 1 << 5;
const CHROMAGGUS: u8 = 1 << 6;
const NEFARIAN: u8 = 1 << 7;
const DRAKES: u8 = FIREMAW | EBONROC | FLAMEGOR;

// SetData(DONE) reopens fight entrances too. OnObjectCreate only restores
// progression doors, including Chromaggus's already opened side door.
fn doors_on_death(killed: u8) -> &'static [u32] {
    match killed {
        RAZORGORE => &[ENTRANCE, 176965],
        VAELASTRASZ => &[176965, 179364],
        LASHLAYER => &[179365],
        CHROMAGGUS => &[179117],
        NEFARIAN => &[176966],
        _ => &[],
    }
}

fn opened_by(entry: u32) -> u8 {
    match entry {
        176965 => RAZORGORE,
        179364 => VAELASTRASZ,
        179365 => LASHLAYER,
        179116 | 179117 => CHROMAGGUS,
        _ => 0,
    }
}

fn boss(entry: u32) -> u8 {
    match entry {
        12435 => RAZORGORE,
        13020 => VAELASTRASZ,
        12017 => LASHLAYER,
        11983 => FIREMAW,
        14601 => EBONROC,
        11981 => FLAMEGOR,
        14020 => CHROMAGGUS,
        11583 => NEFARIAN,
        _ => 0,
    }
}

// go_egg_razAI::OnUse consumes the egg for any user. Keep the hidden copies
// until failure so each GUID contributes once and no timer brings it back.
pub(crate) fn use_egg(ctx: &ReducerContext, egg: &mut GameObject) -> bool {
    if egg.template_entry != EGG || egg.map_id != MAP || egg.instance_id == 0 {
        return false;
    }
    if live_instance_for(ctx, egg.instance_id, MAP)
        .is_some_and(|run| run.blackwing_done & RAZORGORE == 0)
    {
        egg.state = 1;
        egg.despawned = true;
        egg.respawn_at_micros = 0;
    }
    true
}

fn destroyed_eggs(ctx: &ReducerContext, instance_id: u64) -> impl Iterator<Item = GameObject> + '_ {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((EGG, MAP, instance_id))
        .filter(|egg| egg.despawned && egg.state == 1 && egg.respawn_at_micros == 0)
}

fn set_doors(ctx: &ReducerContext, instance_id: u64, entries: &[u32], open: bool) {
    for &entry in entries {
        for mut door in
            ctx.db
                .game_gameobject()
                .by_template_scope()
                .filter((entry, MAP, instance_id))
        {
            door.state = u8::from(open);
            door.respawn_at_micros = 0;
            door.update(ctx);
        }
    }
}

fn fail_razorgore(ctx: &ReducerContext, instance_id: u64) {
    for egg in destroyed_eggs(ctx, instance_id) {
        crate::gameobject::respawn(ctx, egg);
    }
    set_doors(ctx, instance_id, &[ENTRANCE], true);
}

// Victor starts the final encounter. His temporary copy in Vaelastrasz's
// introduction is unrelated. Nefarian himself reopens the door on evade.
fn entrance(entry: u32) -> Option<(u8, u32)> {
    match entry {
        12435 => Some((RAZORGORE, ENTRANCE)),
        13020 => Some((VAELASTRASZ, 176965)),
        10162 => Some((NEFARIAN, 176966)),
        _ => None,
    }
}

pub(crate) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id == MAP
        && unit.entry == 11583
        && unit.instance_id != 0
        && super::run_is_live(ctx, unit.instance_id, MAP)
    {
        set_doors(ctx, unit.instance_id, &[176966], true);
    }
}

pub(crate) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    let Some((encounter, door)) = entrance(unit.entry) else {
        return;
    };
    if unit.map_id != MAP
        || unit.instance_id == 0
        || live_instance_for(ctx, unit.instance_id, MAP)
            .is_none_or(|run| run.blackwing_done & encounter != 0)
        || (encounter == NEFARIAN
            && ctx
                .db
                .game_creature_spawn()
                .guid()
                .find(unit.guid)
                .is_none_or(|spawn| spawn.source_guid == 0))
    {
        return;
    }
    if !engaged && encounter == RAZORGORE {
        fail_razorgore(ctx, unit.instance_id);
    } else {
        set_doors(ctx, unit.instance_id, &[door], !engaged);
    }
}

pub(crate) fn creature_died(ctx: &ReducerContext, victim: &WorldEntity) {
    if victim.map_id != MAP || victim.instance_id == 0 {
        return;
    }
    let killed = boss(victim.entry);
    if killed == 0 {
        return;
    }
    let Some(mut run) = live_instance_for(ctx, victim.instance_id, MAP) else {
        return;
    };
    if run.blackwing_done & killed != 0 {
        return;
    }
    if killed == RAZORGORE && destroyed_eggs(ctx, victim.instance_id).count() < EGGS_COUNT {
        fail_razorgore(ctx, victim.instance_id);
        return;
    }
    run.blackwing_done |= killed;
    ctx.db.game_instance().instance_id().update(run);
    set_doors(ctx, victim.instance_id, doors_on_death(killed), true);
}

pub(crate) fn restore_object(ctx: &ReducerContext, object: &mut GameObject) {
    let hide = matches!(object.template_entry, EGG | ORB);
    let required = if hide {
        RAZORGORE
    } else {
        opened_by(object.template_entry)
    };
    if required != 0
        && object.map_id == MAP
        && object.instance_id != 0
        && live_instance_for(ctx, object.instance_id, MAP)
            .is_some_and(|run| run.blackwing_done & required != 0)
    {
        if hide || required == LASHLAYER {
            object.despawned = true;
        } else {
            object.state = 1;
        }
        object.respawn_at_micros = 0;
    }
}

// OnCreatureRespawn skips the suppression room after Lashlayer and the drakes'
// guards only after all three deaths. A kill never despawns living guards.
fn required_kills(entry: u32) -> u8 {
    match entry {
        12557 | 14456 => RAZORGORE,
        10162 => NEFARIAN,
        14022..=14025 | 12458 | 12463..=12465 | 12467 | 12468 => LASHLAYER,
        12459 | 12457 | 12460 | 13996 | 12461 => DRAKES,
        _ => boss(entry),
    }
}

fn defeated(done: u8, entry: u32) -> bool {
    let required = required_kills(entry);
    required != 0 && done & required == required
}

pub(crate) fn blocks_respawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if spawn.map_id != MAP || spawn.instance_id == 0 {
        return false;
    }
    // The Vaelastrasz event summons a temporary copy of Lord Victor Nefarius.
    if spawn.entry == 10162 && spawn.source_guid == 0 {
        return false;
    }
    live_instance_for(ctx, spawn.instance_id, MAP)
        .is_some_and(|run| defeated(run.blackwing_done, spawn.entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackwing_doors_distinguish_death_from_creation() {
        assert_eq!(doors_on_death(boss(12435)), &[176964, 176965]);
        assert_eq!(doors_on_death(boss(13020)), &[176965, 179364]);
        assert_eq!(opened_by(176965), RAZORGORE);
        assert_eq!(opened_by(179364), VAELASTRASZ);
        assert_eq!(doors_on_death(boss(14020)), &[179117]);
        assert_eq!(opened_by(179116), CHROMAGGUS);
        assert_eq!(opened_by(179117), CHROMAGGUS);
        assert_eq!(doors_on_death(boss(11583)), &[176966]);
        for entry in [176964, 179115, 176966] {
            assert_eq!(opened_by(entry), 0);
        }
        assert_eq!(boss(10162), 0);
        assert!(defeated(boss(11583), 10162));
        assert!(!defeated(boss(13020), 10162));
        for entry in [12557, 14456] {
            assert!(defeated(RAZORGORE, entry));
            assert!(!defeated(VAELASTRASZ, entry));
        }
    }

    #[test]
    fn only_encounter_starters_control_their_entrances() {
        assert_eq!(entrance(12435), Some((RAZORGORE, 176964)));
        assert_eq!(entrance(13020), Some((VAELASTRASZ, 176965)));
        assert_eq!(entrance(10162), Some((NEFARIAN, 176966)));
        for entry in [11583, 12017, 11983, 14601, 11981, 14020] {
            assert_eq!(entrance(entry), None);
        }
    }

    #[test]
    fn blackwing_guards_require_three_distinct_drakes() {
        for guard in [12459, 12457, 12460, 13996, 12461] {
            for missing in [11983, 14601, 11981] {
                let done = [12017, 11983, 14601, 11981, 11983]
                    .into_iter()
                    .filter(|entry| *entry != missing)
                    .fold(0, |done, entry| done | boss(entry));
                assert!(!defeated(done, guard));
                assert!(defeated(done | boss(missing), guard));
            }
        }
        assert!(defeated(boss(12017), 12468));
        assert!(!defeated(u8::MAX, 12466));
        assert!(defeated(FIREMAW, 11983));
        assert!(!defeated(FIREMAW, 14601));
    }
}
