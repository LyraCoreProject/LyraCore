//! Stranglethorn Fever (stranglethorn_vale.cpp, npc_witch_doctor_unbagwa).
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    presentation::{apply_relay_faction, apply_relay_npc_flags, restore_faction},
    SummonLocation, TickScope,
};
use crate::{combat, game_world_entity, threat, time, WorldEntity};
use lyracore_shared::constants::npc_flags::QUESTGIVER;
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

pub(crate) const ENTRY: u32 = 1449;
const QUEST: u32 = 349;
const WAVES: [&[u32]; 3] = [
    &[1511; 3],
    &[1511, 1511, 1511, 1511, 1516],
    &[1511, 1511, 1511, 1511, 1511, 1514],
];
const DELAY_MS: u64 = 10_000;

#[table(
    accessor = game_unbagwa_event,
    name = "volatile_game_unbagwa_event",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct UnbagwaEvent {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub waves: u8,
    pub attackers: Vec<u64>,
    pub aborted: bool,
}
crate::outside_table_catalog!(game_unbagwa_event);

impl UnbagwaEvent {
    fn new(creature_guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            due_ms: now + DELAY_MS,
            waves: 0,
            attackers: Vec::new(),
            aborted: false,
        }
    }

    fn start_wave(&mut self, now: u64) -> Option<&'static [u32]> {
        // UpdateAI uses a strict timer comparison and pauses it during a wave.
        if now <= self.due_ms {
            return None;
        }
        let wave = *WAVES.get(usize::from(self.waves))?;
        self.waves += 1;
        self.due_ms = u64::MAX;
        Some(wave)
    }

    // A corpse can disappear after the next wave has already started.
    fn remove(&mut self, guid: u64, alive: bool, now: u64) -> Option<bool> {
        let index = self
            .attackers
            .iter()
            .position(|&attacker| attacker == guid)?;
        self.attackers.swap_remove(index);
        self.aborted |= alive;
        if !self.attackers.is_empty() {
            return Some(false);
        }
        if self.aborted || usize::from(self.waves) == WAVES.len() {
            return Some(true);
        }
        self.due_ms = now + DELAY_MS;
        Some(false)
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_unbagwa_event().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, guid: u64) {
    forget(ctx, guid);
    let _ = apply_relay_npc_flags(ctx, guid, QUESTGIVER, RelayFlagOperation::Add);
    restore_faction(ctx, guid);
}

// Reward packets can outlive the questgiver flag.
pub(crate) fn blocked(ctx: &ReducerContext, npc: &WorldEntity, quest: u32) -> bool {
    npc.entry == ENTRY
        && quest == QUEST
        && (npc.dead
            || ctx
                .db
                .game_unbagwa_event()
                .creature_guid()
                .find(npc.guid)
                .is_some())
}

pub(crate) fn reward(ctx: &ReducerContext, entry: u32, guid: u64, quest: u32) -> bool {
    if entry != ENTRY || quest != QUEST {
        return false;
    }
    if let Some(npc) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|npc| npc.entry == ENTRY && !blocked(ctx, npc, quest))
    {
        ctx.db.game_unbagwa_event().insert(UnbagwaEvent::new(
            guid,
            npc.instance_id,
            time::now_ms(ctx),
        ));
        let _ = apply_relay_npc_flags(ctx, guid, QUESTGIVER, RelayFlagOperation::Remove);
        let _ = apply_relay_faction(ctx, guid, 113, false);
    }
    true
}

pub(super) fn removed(ctx: &ReducerContext, guid: u64, summon: u64, alive: bool) {
    let rows = ctx.db.game_unbagwa_event();
    let Some(mut row) = rows.creature_guid().find(guid) else {
        return;
    };
    match row.remove(summon, alive, time::now_ms(ctx)) {
        Some(true) => reset(ctx, guid),
        Some(false) => {
            rows.creature_guid().update(row);
        }
        None => {}
    }
}

fn location(dx: f32, dy: f32) -> SummonLocation {
    SummonLocation {
        x: -13_773.623 + dx,
        y: -3.8856 + dy,
        z: 41.5641,
        orientation: 5.7,
        lifetime_ms: 180_000,
        despawn: SummonDespawn::TimedOrDead,
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_unbagwa_event();
    let due: Vec<_> = rows
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(npc) =
            ctx.db.game_world_entity().guid().find(guid).filter(|npc| {
                npc.entry == ENTRY && !npc.dead && npc.instance_id == row.instance_id
            })
        else {
            forget(ctx, guid);
            continue;
        };
        let Some(wave) = row.start_wave(now) else {
            continue;
        };
        let mut rng = ctx.rng();
        for &entry in wave {
            let at = location(rng.gen_range(-3.0..=3.0), rng.gen_range(-3.0..=3.0));
            match super::place_temporary_summon(ctx, &npc, entry, at) {
                Ok(attacker) => row.attackers.push(attacker),
                Err(error) => {
                    spacetimedb::log::warn!("Unbagwa could not summon {entry}: {error}");
                    row.aborted = true;
                }
            }
        }
        if row.attackers.is_empty() {
            reset(ctx, guid);
            continue;
        }
        let active = rows.creature_guid().update(row);
        for attacker in active.attackers {
            threat::add_threat(ctx, guid, attacker, 5);
            combat::arm_creature_engagement(ctx, attacker, guid, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_ten_seconds_after_reward_and_each_clear_then_resets_on_final_death() {
        let mut event = UnbagwaEvent::new(1, 0, 100);
        let mut now = 100;
        for (index, (count, last)) in [(3, 1511), (5, 1516), (6, 1514)].into_iter().enumerate() {
            now += 10_000;
            assert_eq!(event.start_wave(now), None);
            let wave = event.start_wave(now + 1).unwrap();
            assert_eq!(wave.len(), count);
            assert_eq!(wave[count - 1], last);
            assert!(wave[..count - 1].iter().all(|&entry| entry == 1511));
            event.attackers = (1..=count as u64).collect();
            now += 40_000;
            assert_eq!(event.start_wave(now), None);
            for guid in 1..=count as u64 {
                assert_eq!(
                    event.remove(guid, false, now),
                    Some(index == 2 && guid == count as u64)
                );
            }
        }
        assert_eq!(event.start_wave(now + 100_000), None);
    }

    #[test]
    fn living_timeout_aborts_only_after_the_rest_leave_and_ignores_stale_callbacks() {
        let mut event = UnbagwaEvent::new(1, 0, 0);
        event.start_wave(10_001).unwrap();
        event.attackers = vec![7, 8, 9];
        assert_eq!(event.remove(7, false, 11_000), Some(false));
        assert_eq!(event.remove(7, true, 12_000), None);
        assert!(!event.aborted);
        assert_eq!(event.remove(8, true, 190_001), Some(false));
        assert_eq!(event.start_wave(210_000), None);
        assert_eq!(event.remove(9, false, 210_001), Some(true));
    }

    #[test]
    fn apes_spawn_in_a_six_yard_square_for_three_minutes() {
        let at = location(-3.0, 3.0);
        assert_eq!((at.x, at.y), (-13_776.623, -3.8856_f32 + 3.0));
        assert_eq!((at.z, at.orientation), (41.5641, 5.7));
        assert_eq!(at.lifetime_ms, 180_000);
        assert_eq!(at.despawn, SummonDespawn::TimedOrDead);
    }
}
