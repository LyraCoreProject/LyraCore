use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::combat::EnvironmentalHit;
use crate::{game_world_entity, world::WorldEntity};

const FULL_AIR_MICROS: i64 = 60_000_000;
const PULSE_INTERVAL_MICROS: i64 = 2_000_000;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MirrorTimerAdvance {
    pub remaining_micros: i64,
    pub pulse: bool,
    carry_micros: i64,
}

impl MirrorTimerAdvance {
    // While empty, keep the time since the last pulse across scheduler updates.
    pub(crate) fn evaluated_at(&self, now: Timestamp) -> Timestamp {
        Timestamp::from_micros_since_unix_epoch(
            now.to_micros_since_unix_epoch() - self.carry_micros,
        )
    }
}

fn advance_breath(
    remaining_micros: i64,
    draining: bool,
    elapsed_micros: i64,
) -> MirrorTimerAdvance {
    advance_mirror_timer(remaining_micros, FULL_AIR_MICROS, draining, elapsed_micros)
}

pub(crate) fn advance_mirror_timer(
    remaining_micros: i64,
    full_micros: i64,
    draining: bool,
    elapsed_micros: i64,
) -> MirrorTimerAdvance {
    let elapsed = elapsed_micros.max(0);
    let remaining = remaining_micros.clamp(0, full_micros);
    if !draining {
        let restored =
            elapsed.saturating_mul(i64::from(lyracore_protocol::codec::MIRROR_RECOVERY_SCALE));
        return MirrorTimerAdvance {
            remaining_micros: remaining.saturating_add(restored).min(full_micros),
            pulse: false,
            carry_micros: 0,
        };
    }
    if remaining > 0 {
        return MirrorTimerAdvance {
            remaining_micros: (remaining - elapsed).max(0),
            pulse: elapsed >= remaining,
            carry_micros: 0,
        };
    }

    let pulse = elapsed >= PULSE_INTERVAL_MICROS;
    MirrorTimerAdvance {
        remaining_micros: 0,
        pulse,
        carry_micros: if pulse {
            elapsed - PULSE_INTERVAL_MICROS
        } else {
            elapsed
        },
    }
}

pub(crate) fn mirror_timer_damage(max_health: u32, level: u32, roll: u32) -> u32 {
    (max_health / 5).saturating_add(roll % level.max(1))
}

#[table(accessor = game_breath_state)]
pub struct BreathState {
    #[primary_key]
    pub entity_guid: u64,
    pub remaining_air_micros: i64,
    pub last_evaluated: Timestamp,
    pub draining: bool,
}

impl BreathState {
    fn change_submersion(&mut self, submerged: bool, now: Timestamp) -> bool {
        // Leave time on an unchanged timer for the scheduler to apply damage.
        if self.draining == submerged {
            return false;
        }
        let elapsed =
            now.to_micros_since_unix_epoch() - self.last_evaluated.to_micros_since_unix_epoch();
        self.remaining_air_micros =
            advance_breath(self.remaining_air_micros, self.draining, elapsed).remaining_micros;
        self.last_evaluated = now;
        self.draining = submerged;
        true
    }

    fn tick(&mut self, now: Timestamp) -> bool {
        let elapsed =
            now.to_micros_since_unix_epoch() - self.last_evaluated.to_micros_since_unix_epoch();
        let advanced = advance_breath(self.remaining_air_micros, self.draining, elapsed);
        self.remaining_air_micros = advanced.remaining_micros;
        self.last_evaluated = advanced.evaluated_at(now);
        advanced.pulse
    }
}

crate::character_owned!(delete, fn sweep_delete_game_breath_state(ctx, character_guid) {
    clear(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_breath_state());

#[table(accessor = game_breath_schedule, scheduled(tick_breath))]
pub struct BreathSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

pub(crate) fn eligible(entity: &WorldEntity) -> bool {
    entity.is_player()
        && !entity.dead
        && !entity.godmode
        && entity.player_flags & lyracore_shared::constants::player_flags::GHOST == 0
}

pub(crate) fn clear(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_breath_state().entity_guid().delete(guid) {
        crate::breath_relay::stop(ctx, guid);
    }
}

pub(crate) fn update_environment(ctx: &ReducerContext, mover: &WorldEntity) {
    if !crate::fatigue::feels_fatigue(mover) {
        return;
    }
    let at = crate::world::Position::stored(mover);
    let Some(liquid) = crate::terrain::liquid_at(ctx, mover.map_id, at) else {
        clear(ctx, mover.guid);
        crate::fatigue::clear(ctx, mover.guid);
        return;
    };
    if eligible(mover) {
        update_breath_edge(
            ctx,
            mover.guid,
            crate::terrain::is_submerged(at.z, Some(liquid.level)),
        );
    }
    let deep = liquid.deep
        && mover.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT == 0
        && !crate::taxi::is_in_flight(ctx, mover.guid);
    crate::fatigue::update_fatigue_edge(ctx, mover, deep);
}

fn update_breath_edge(ctx: &ReducerContext, guid: u64, submerged: bool) {
    let states = ctx.db.game_breath_state();
    let now = crate::time::now(ctx);
    let remaining = match states.entity_guid().find(guid) {
        None if submerged => {
            states.insert(BreathState {
                entity_guid: guid,
                remaining_air_micros: FULL_AIR_MICROS,
                last_evaluated: now,
                draining: true,
            });
            FULL_AIR_MICROS
        }
        None => return,
        Some(mut state) => {
            if !state.change_submersion(submerged, now) {
                return;
            }
            if !submerged && state.remaining_air_micros == FULL_AIR_MICROS {
                clear(ctx, guid);
                return;
            }
            states.entity_guid().update(state).remaining_air_micros
        }
    };
    crate::breath_relay::start(
        ctx,
        guid,
        submerged,
        (remaining / 1000) as u32,
        (FULL_AIR_MICROS / 1000) as u32,
    );
}

#[reducer]
pub fn tick_breath(ctx: &ReducerContext, _schedule: BreathSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    crate::fatigue::tick_fatigue(ctx);
    crate::drunk::tick_sobering(ctx);
    let now = crate::time::now(ctx);
    let states = ctx.db.game_breath_state();
    let active: Vec<BreathState> = states.iter().collect();
    for mut state in active {
        let entity_guid = state.entity_guid;
        let Some(entity) = ctx.db.game_world_entity().guid().find(entity_guid) else {
            clear(ctx, entity_guid);
            continue;
        };
        if !eligible(&entity) {
            clear(ctx, entity_guid);
            continue;
        }
        let pulse = state.tick(now);
        if !state.draining && state.remaining_air_micros == FULL_AIR_MICROS {
            clear(ctx, entity_guid);
            continue;
        }
        states.entity_guid().update(state);

        if pulse
            && crate::combat::deal_environmental_damage(
                ctx,
                entity_guid,
                mirror_timer_damage(entity.max_health, entity.level, ctx.random::<u32>()),
                crate::breath_relay::drowning_damage,
            ) == EnvironmentalHit::Hurt
        {
            crate::combat::wear_for_environmental_damage(ctx, entity_guid, 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swimming_between_ticks_does_not_postpone_drowning() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut state = BreathState {
            entity_guid: 1,
            remaining_air_micros: 500_000,
            last_evaluated: at(0),
            draining: true,
        };
        assert!(!state.change_submersion(true, at(600_000)));
        assert!(state.tick(at(1_000_000)));
        assert!(!state.change_submersion(true, at(1_500_000)));
        assert!(!state.tick(at(2_000_000)));
        assert!(!state.change_submersion(true, at(2_500_000)));
        assert!(state.tick(at(3_000_000)));
        assert!(state.change_submersion(false, at(3_500_000)));
        assert!(!state.tick(at(6_000_000)));
        assert!(state.remaining_air_micros > 0);
    }

    #[test]
    fn draining_to_zero_pulses_once_even_when_late() {
        assert!(!advance_breath(200_000, true, 199_999).pulse);
        for elapsed in [200_000, 300_000, 20_000_000] {
            let expired = advance_breath(200_000, true, elapsed);
            assert_eq!(expired.remaining_micros, 0);
            assert!(expired.pulse);
            assert_eq!(expired.carry_micros, 0);
        }
    }

    #[test]
    fn empty_bar_accumulates_short_updates_and_preserves_late_time() {
        let mut last = 0;
        for (now, expected) in [
            (500_000, false),
            (1_999_999, false),
            (2_000_000, true),
            (7_000_000, true),
            (7_500_000, true),
            (7_999_999, false),
            (8_000_000, true),
        ] {
            let advanced = advance_breath(0, true, now - last);
            assert_eq!(advanced.pulse, expected);
            last = advanced
                .evaluated_at(Timestamp::from_micros_since_unix_epoch(now))
                .to_micros_since_unix_epoch();
        }
    }

    #[test]
    fn refill_clears_pulse_time_and_clamps_to_full() {
        let refill = advance_breath(0, false, 3_000_000);
        assert_eq!(refill.remaining_micros, 30_000_000);
        assert!(!refill.pulse);
        assert_eq!(refill.carry_micros, 0);
        assert_eq!(
            advance_breath(54_000_000, false, 2_000_000).remaining_micros,
            FULL_AIR_MICROS
        );
    }

    #[test]
    fn diving_again_during_recovery_keeps_only_the_air_already_restored() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut state = BreathState {
            entity_guid: 1,
            remaining_air_micros: 4_000_000,
            last_evaluated: at(0),
            draining: true,
        };
        assert!(state.change_submersion(false, at(1_000_000)));
        assert_eq!(state.remaining_air_micros, 3_000_000);
        assert!(state.change_submersion(true, at(1_500_000)));
        assert_eq!(state.remaining_air_micros, 8_000_000);
        assert!(state.tick(at(9_500_000)));
    }

    #[test]
    fn drowning_rounds_down_before_adding_the_level_roll() {
        assert_eq!(mirror_timer_damage(101, 1, 42), 20);
        assert_eq!(mirror_timer_damage(101, 60, 59), 79);
    }
}
