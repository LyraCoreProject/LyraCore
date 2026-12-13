//! A dormant spawn is invisible and cannot acquire a target. Use its native
//! respawn deadline to admit each patrol after its boss falls.
use super::*;
use spacetimedb::TimeDuration;

pub(super) const MAP: u32 = 36;
pub(super) const RHAHK: u32 = key(MAP, 1);
pub(super) const SNEED: u32 = key(MAP, 2);
pub(super) const GILNID: u32 = key(MAP, 3);

fn patrol(entry: u32, delay: u32) -> Option<u32> {
    match (entry, delay) {
        (634 | 1729, 43199) => Some(RHAHK),
        (4417 | 4418, 43201) => Some(GILNID),
        _ => None,
    }
}

pub(super) fn hidden(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    patrol(spawn.entry, spawn.respawn_secs)
        .is_some_and(|id| get_encounter_state(ctx, spawn.instance_id, id) != ENCOUNTER_DONE)
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if matches!(unit.entry, 634 | 1729 | 4417 | 4418)
        && ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(unit.guid)
            .is_some_and(|s| patrol(s.entry, s.respawn_secs).is_some())
    {
        if let Err(error) = apply_relay_faction(ctx, unit.guid, 17, false) {
            spacetimedb::log::warn!("Deadmines patrol {}: {error}", unit.guid);
        }
    }
}

fn release(id: u32) -> (u32, i64) {
    match id {
        RHAHK => (13965, 60),
        SNEED => (16400, 0),
        GILNID => (16399, 30),
        _ => unreachable!(),
    }
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity, id: u32) {
    if get_encounter_state(ctx, boss.instance_id, id) == ENCOUNTER_DONE {
        return;
    }
    upsert_state_row(ctx, boss.instance_id, id, ENCOUNTER_DONE, 0);
    let (door, seconds) = release(id);
    set_object(ctx, boss, door, true);
    if seconds == 0 {
        return;
    }
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(seconds * 1_000_000))
        .unwrap_or(now);
    let at = crate::world::position(ctx, boss);
    let spawns = ctx.db.game_creature_spawn();
    for mut spawn in spawns.by_instance().filter(boss.instance_id) {
        if patrol(spawn.entry, spawn.respawn_secs) == Some(id)
            && (spawn.x - at.x).powi(2) + (spawn.y - at.y).powi(2) + (spawn.z - at.z).powi(2)
                <= 400.0 * 400.0
        {
            spawn.respawn_at = due;
            spawns.guid().update(spawn);
        }
    }
}

#[test]
fn patrols_require_both_the_entry_and_the_authored_delay() {
    for entry in [634, 1729] {
        assert_eq!(patrol(entry, 43199).map(release), Some((13965, 60)));
        assert_eq!(patrol(entry, 43201), None);
    }
    for entry in [4417, 4418] {
        assert_eq!(patrol(entry, 43201).map(release), Some((16399, 30)));
        assert_eq!(patrol(entry, 43199), None);
    }
    assert_eq!(patrol(644, 43199), None);
    assert_eq!(release(SNEED), (16400, 0));
}
