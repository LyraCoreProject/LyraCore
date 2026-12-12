//! vmangos d9173eca blackwing_lair.h and instance_blackwing_lair.cpp. Only DONE
//! survives a reload here. Bit positions are the persisted TYPE_* encounter numbers.

use spacetimedb::ReducerContext;

use super::{game_gameobject, game_instance, live_instance_for};
use crate::{CreatureSpawn, GameObject, WorldEntity};

const MAP: u32 = 469;
const LASHLAYER_DOOR: u32 = 179365;
const LASHLAYER: u8 = 1 << 2;
const FIREMAW: u8 = 1 << 3;
const EBONROC: u8 = 1 << 4;
const FLAMEGOR: u8 = 1 << 5;
const DRAKES: u8 = FIREMAW | EBONROC | FLAMEGOR;

fn boss(entry: u32) -> u8 {
    match entry {
        12017 => LASHLAYER,
        11983 => FIREMAW,
        14601 => EBONROC,
        11981 => FLAMEGOR,
        _ => 0,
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
    run.blackwing_done |= killed;
    ctx.db.game_instance().instance_id().update(run);

    if killed == LASHLAYER {
        for mut door in ctx.db.game_gameobject().by_template_scope().filter((
            LASHLAYER_DOOR,
            MAP,
            victim.instance_id,
        )) {
            open(&mut door);
            door.update(ctx);
        }
    }
}

fn open(door: &mut GameObject) {
    door.state = 1;
    door.respawn_at_micros = 0;
}

pub(crate) fn restore_door(ctx: &ReducerContext, door: &mut GameObject) {
    if door.map_id == MAP
        && door.template_entry == LASHLAYER_DOOR
        && door.instance_id != 0
        && live_instance_for(ctx, door.instance_id, MAP)
            .is_some_and(|run| run.blackwing_done & LASHLAYER != 0)
    {
        open(door);
    }
}

// OnCreatureRespawn skips the suppression room after Lashlayer and the drakes'
// guards only after all three deaths. A kill never despawns living guards.
fn required_kills(entry: u32) -> u8 {
    match entry {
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
    live_instance_for(ctx, spawn.instance_id, MAP)
        .is_some_and(|run| defeated(run.blackwing_done, spawn.entry))
}

#[cfg(test)]
mod tests {
    use super::*;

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
