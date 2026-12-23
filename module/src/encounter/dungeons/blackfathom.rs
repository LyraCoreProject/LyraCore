//! instance_blackfathom_deeps.cpp and go_fire_of_akumai.
use super::*;
use crate::creatures::{
    eventai::{
        self,
        mobility::{game_creature_ai_summon_origin, place_delayed_summon, SummonDespawn},
        movement, RelayForcedMovement,
    },
    tick::CreaturePathPoint,
    SummonLocation,
};
use crate::encounter::get_encounter_data;
use crate::time;
use spacetimedb::{reducer, table, ScheduleAt, Timestamp};

pub(in crate::encounter) const MAP: u32 = 48;
const KELRIS: u32 = key(MAP, 10);
const SHRINE: u32 = key(MAP, 11);
pub(super) const AQUANIS: u32 = key(MAP, 12);
const PORTAL: u32 = 21117;
// Script GetData uses DONE = 3, unlike the package state column.
const DONE: u32 = 3;

fn portal_ready(mut data: impl FnMut(u32) -> u32) -> bool {
    data(KELRIS) == DONE && data(SHRINE) == DONE
}

pub(super) fn reopen(ctx: &ReducerContext, go: &GameObject) -> bool {
    go.template_entry == PORTAL && portal_ready(|id| get_encounter_data(ctx, go.instance_id, id))
}

pub(crate) fn open_if_ready(ctx: &ReducerContext, instance: u64) {
    if portal_ready(|id| get_encounter_data(ctx, instance, id)) {
        super::set_object_in(ctx, MAP, instance, PORTAL, true);
    }
}

#[table(
    accessor = game_blackfathom_shrine,
    name = "volatile_game_blackfathom_shrine",
    scheduled(advance_blackfathom),
)]
pub struct BlackfathomShrine {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub lit: u8,
    // In use order, independent of the fire's entry. Zero means already spawned.
    pub waves: Vec<u64>,
    pub attackers: Vec<u64>,
    pub check: u64,
}
crate::outside_table_catalog!(game_blackfathom_shrine);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_blackfathom_shrine().instance().delete(instance);
}

fn fire(entry: u32) -> u8 {
    match entry {
        21118..=21121 => 1 << (entry - 21118),
        _ => 0,
    }
}

pub(crate) fn lit(ctx: &ReducerContext, go: &GameObject) -> bool {
    let bit = fire(go.template_entry);
    go.map_id == MAP
        && go.instance_id != 0
        && bit != 0
        && (ctx
            .db
            .game_blackfathom_shrine()
            .instance()
            .find(go.instance_id)
            .is_some_and(|s| s.lit & bit != 0)
            || get_encounter_data(ctx, go.instance_id, SHRINE) == DONE)
}

impl BlackfathomShrine {
    fn new(instance: u64) -> Self {
        BlackfathomShrine {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(Timestamp::UNIX_EPOCH),
            instance,
            lit: 0,
            waves: vec![],
            attackers: vec![],
            check: 0,
        }
    }

    fn light(&mut self, bit: u8, now: u64) -> bool {
        if bit == 0 || self.lit & bit != 0 {
            return false;
        }
        self.lit |= bit;
        self.waves.push(now + 3_000_000);
        self.check = now + 5_000_000;
        true
    }

    fn next(&self) -> Option<u64> {
        // Before the fourth fire an end check cannot succeed. Park between uses.
        self.waves
            .iter()
            .copied()
            .find(|&due| due != 0)
            .or_else(|| (self.waves.len() == 4).then_some(self.check))
    }

    fn arm(mut self, ctx: &ReducerContext) {
        // A new fire replaces this row. Keep idle schedules below the host's
        // maximum delay, which rules out timer_never for scheduled tables.
        let micros = self
            .next()
            .unwrap_or_else(|| time::now_micros(ctx) + 86_400_000_000);
        let due = Timestamp::from_micros_since_unix_epoch(micros as i64);
        self.scheduled_at = time::schedule_time(ctx, due);
        self.scheduled_id = 0;
        ctx.db.game_blackfathom_shrine().insert(self);
    }

    fn finished(&self, now: u64, alive: impl FnMut(&u64) -> bool) -> bool {
        self.waves.len() == 4
            && now >= self.check
            && self.waves.iter().all(|&due| due == 0)
            && !self.attackers.iter().any(alive)
    }
}

pub(crate) fn enabled(ctx: &ReducerContext, go: &GameObject) -> bool {
    let instance = go.instance_id;
    // OnUse returns false before Kelris dies, allowing the ordinary button use.
    go.map_id == MAP
        && instance != 0
        && fire(go.template_entry) != 0
        && get_encounter_data(ctx, instance, KELRIS) == DONE
        && crate::instance::run_is_live(ctx, instance, MAP)
}

pub(crate) fn light(ctx: &ReducerContext, mut go: GameObject) {
    let instance = go.instance_id;
    if get_encounter_data(ctx, instance, SHRINE) == DONE {
        return;
    }
    let mut shrine = ctx
        .db
        .game_blackfathom_shrine()
        .instance()
        .find(instance)
        .unwrap_or_else(|| BlackfathomShrine::new(instance));
    if shrine.light(fire(go.template_entry), time::now_micros(ctx)) {
        clear(ctx, instance);
        shrine.arm(ctx);
        upsert_state_row(ctx, instance, SHRINE, ENCOUNTER_IN_PROGRESS, 1);
        let already_active = go.state == 1;
        go.state = 1;
        go.respawn_at_micros = 0;
        let go = go.update(ctx);
        if already_active {
            crate::native::object::flags_changed(ctx, &go);
        }
    }
}

const POSITIONS: [(f32, f32, f32, f32); 6] = [
    (-768.949, -174.413, -25.87, 3.09),
    (-768.888, -164.238, -25.87, 3.09),
    (-768.951, -153.911, -25.88, 3.09),
    (-867.782, -174.352, -25.87, 6.27),
    (-867.875, -164.089, -25.87, 6.27),
    (-867.859, -153.927, -25.88, 6.27),
];
const WAVES: [(u32, &[usize]); 4] = [
    (4825, &[0, 1, 5, 4]),
    (4978, &[1, 4]),
    (4815, &[0, 2, 3, 4]),
    (4977, &[0, 0, 1, 2, 3, 4, 5, 5]),
];

fn locations(wave: usize) -> impl Iterator<Item = SummonLocation> {
    let (_, slots) = WAVES[wave];
    slots.iter().enumerate().map(move |(i, &slot)| {
        let (x, mut y, z, orientation) = POSITIONS[slot];
        // The first of each pair is offset by half INTERACTION_DISTANCE.
        if slots.get(i + 1) == Some(&slot) {
            y -= 2.5;
        }
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::WithCorpse,
        }
    })
}

fn spawn(ctx: &ReducerContext, instance: u64, wave: usize, attackers: &mut Vec<u64>) {
    // The corpse may already have decayed. The authored spawn retains Kelris's GUID and home.
    let Some(boss) = ctx
        .db
        .game_creature_spawn()
        .by_entry_map()
        .filter((4832u32, MAP))
        .find(|s| s.instance_id == instance)
    else {
        return;
    };
    for location in locations(wave) {
        let guid =
            match place_delayed_summon(ctx, boss.guid, MAP, instance, WAVES[wave].0, location) {
                Ok(guid) => guid,
                Err(error) => {
                    spacetimedb::log::warn!("Blackfathom shrine wave {wave}: {error}");
                    continue;
                }
            };
        attackers.push(guid);
        let _ = movement::apply_relay_walking(ctx, guid, RelayForcedMovement::Walk);
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            let _ = crate::spell::cast_triggered(ctx, guid, 7741, unit.level as u8, guid);
        }
        let origins = ctx.db.game_creature_ai_summon_origin();
        if let Some(mut origin) = origins.creature_guid().find(guid) {
            origin.home = Some(CreaturePathPoint {
                x: boss.x,
                y: boss.y,
                z: boss.z,
            });
            origins.creature_guid().update(origin);
        }
        eventai::start_zone_combat(ctx, guid);
    }
}

#[reducer]
pub fn advance_blackfathom(ctx: &ReducerContext, shrine: BlackfathomShrine) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut shrine = shrine;
    if !ctx
        .db
        .game_blackfathom_shrine()
        .scheduled_id()
        .delete(shrine.scheduled_id)
        || !crate::instance::run_is_live(ctx, shrine.instance, MAP)
    {
        return;
    }
    let now = time::now_micros(ctx);
    for (wave, due) in shrine.waves.iter_mut().enumerate() {
        if *due != 0 && *due <= now {
            spawn(ctx, shrine.instance, wave, &mut shrine.attackers);
            *due = 0;
        }
    }
    if shrine.finished(now, |&guid| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| !unit.dead)
    }) {
        upsert_state_row(ctx, shrine.instance, SHRINE, ENCOUNTER_DONE, DONE);
        open_if_ready(ctx, shrine.instance);
        return;
    }
    if now >= shrine.check {
        shrine.check = now + 1_000_000;
    }
    shrine.arm(ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fires_arm_independent_waves_in_use_order_only_once() {
        let mut shrine = BlackfathomShrine::new(7);
        assert!(!shrine.light(fire(PORTAL), 0));
        assert!(shrine.light(fire(21121), 0));
        assert!(shrine.light(fire(21118), 500_000));
        assert!(!shrine.light(fire(21121), 900_000));
        assert_eq!(shrine.waves, [3_000_000, 3_500_000]);
        assert_eq!(shrine.next(), Some(3_000_000));
        shrine.waves[0] = 0;
        assert_eq!(shrine.next(), Some(3_500_000));
        shrine.waves[1] = 0;
        assert_eq!(shrine.next(), None);
        assert!(!shrine.finished(9_000_000, |_| false));
        assert!(shrine.light(fire(21120), 10_000_000));
        assert!(shrine.light(fire(21119), 10_000_000));
        assert_eq!(shrine.waves, [0, 0, 13_000_000, 13_000_000]);
        assert_eq!(shrine.check, 15_000_000);
    }

    #[test]
    fn shrine_waves_use_the_scripted_positions_and_split_softshell_pairs() {
        assert_eq!(
            WAVES.map(|(entry, slots)| (entry, slots.len())),
            [(4825, 4), (4978, 2), (4815, 4), (4977, 8)]
        );
        let turtles: Vec<_> = locations(0).map(|s| (s.x, s.y)).collect();
        assert_eq!(
            turtles,
            [
                (-768.949, -174.413),
                (-768.888, -164.238),
                (-867.859, -153.927),
                (-867.875, -164.089)
            ]
        );
        let crabs: Vec<_> = locations(3).collect();
        assert_eq!(crabs[1].y - crabs[0].y, 2.5);
        assert_eq!(crabs[7].y - crabs[6].y, 2.5);
        assert!(crabs
            .iter()
            .all(|s| s.lifetime_ms == 0 && s.despawn == SummonDespawn::WithCorpse));
    }

    #[test]
    fn portal_requires_kelris_and_the_last_shrine_attacker() {
        let mut shrine = BlackfathomShrine::new(7);
        for entry in 21118..=21121 {
            assert!(shrine.light(fire(entry), 0));
        }
        shrine.attackers = vec![10, 11, 12];
        assert!(!shrine.finished(5_000_000, |_| false));
        shrine.waves.fill(0);
        assert_eq!(shrine.next(), Some(5_000_000));
        assert!(!shrine.finished(4_999_999, |_| false));
        assert!(!shrine.finished(5_000_000, |&guid| guid == 11));
        assert!(shrine.finished(5_000_000, |_| false));
        for done in [KELRIS, SHRINE, AQUANIS] {
            assert!(!portal_ready(|id| if id == done { DONE } else { 0 }));
        }
        assert!(portal_ready(|id| if matches!(id, KELRIS | SHRINE) {
            DONE
        } else {
            0
        }));
        assert_eq!(
            super::super::death_event(12876, || false),
            Some((48, AQUANIS))
        );
    }
}
