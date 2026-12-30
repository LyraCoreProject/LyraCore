use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::combat::EnvironmentalHit;
use crate::compact::special;
use crate::fatigue::game_fatigue_state;
use crate::{game_world_entity, world::WorldEntity, Aura};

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

// SPELL_AURA_MOD_WATER_BREATHING is preserved in an A_FLAG effect's p1.
fn breath_factor(aura: &Aura) -> f32 {
    if aura.eff_kind == lyracore_shared::spell::taxonomy::A_FLAG && aura.eff_p1 == 155 {
        1.0 + crate::modifiers::stacked_amount(aura.amount, aura.stacks) as f32 / 100.0
    } else {
        1.0
    }
}

fn water_breathing(aura: &Aura) -> bool {
    aura.eff_kind == lyracore_shared::spell::taxonomy::A_FLAG && aura.eff_p1 == 82
}

// Unit::GetMinSwimDepth uses the scaled model, just like the head immersion check.
pub(crate) fn swimming_depth(z: f32, level: f32, height: f32) -> bool {
    level > z + height * 0.75
}

fn capacity(multiplier: f32) -> i64 {
    i64::from(((FULL_AIR_MICROS / 1000) as f32 * multiplier) as u32) * 1000
}

fn full_air(ctx: &ReducerContext, guid: u64) -> i64 {
    capacity(
        crate::spell::auras_on(ctx, guid)
            .map(|aura| breath_factor(&aura))
            .product(),
    )
}

/// MirrorTimer::SetDuration keeps the amount of air already spent.
pub(crate) fn aura_changed(ctx: &ReducerContext, previous: Option<&Aura>, current: Option<&Aura>) {
    if previous.is_some_and(water_breathing) != current.is_some_and(water_breathing) {
        if let Some(unit) = current
            .or(previous)
            .and_then(|aura| ctx.db.game_world_entity().guid().find(aura.target_guid))
            .filter(eligible)
        {
            let at = crate::world::position(ctx, &unit);
            let level = crate::terrain::liquid_at(ctx, unit.map_id, at).map(|liquid| liquid.level);
            update_breath_edge(
                ctx,
                unit.guid,
                crate::terrain::is_submerged(
                    at.z,
                    level,
                    crate::combat::reach::collision_height(ctx, &unit),
                ),
            );
        }
    }
    let old = previous.map_or(1.0, breath_factor);
    let new = current.map_or(1.0, breath_factor);
    if old == new {
        return;
    }
    let Some(aura) = current.or(previous) else {
        return;
    };
    let guid = aura.target_guid;
    let states = ctx.db.game_breath_state();
    let Some(mut state) = states.entity_guid().find(guid) else {
        return;
    };
    let others: f32 = crate::spell::auras_on(ctx, guid)
        .filter(|other| other.id != aura.id)
        .map(|other| breath_factor(&other))
        .product();
    let full = capacity(others * new);
    let spent = capacity(others * old) - state.remaining_air_micros;
    state.remaining_air_micros = (full - spent).clamp(0, full);
    let state = states.entity_guid().update(state);
    send_timer(ctx, &state, full);
}

fn send_timer(ctx: &ReducerContext, state: &BreathState, full: i64) {
    crate::breath_relay::start(
        ctx,
        state.entity_guid,
        state.draining,
        (state.remaining_air_micros / 1000) as u32,
        (full / 1000) as u32,
    );
}

// Account for time before the freeze once. An already-empty bar can have
// a fraction of its two-second damage pulse left. Shift its clock on resume.
fn change_clock(remaining: &mut i64, last: &mut Timestamp, now: Timestamp, since: Option<i64>) {
    let at = now.to_micros_since_unix_epoch();
    let previous = last.to_micros_since_unix_epoch();
    match since {
        Some(start) => {
            let carry = if start > 0 {
                start.saturating_sub(previous).max(0)
            } else {
                0
            };
            *last = Timestamp::from_micros_since_unix_epoch(at.saturating_sub(carry));
        }
        None if *remaining > 0 => {
            let spent = at.saturating_sub(previous).clamp(0, *remaining);
            *remaining -= spent;
            *last = Timestamp::from_micros_since_unix_epoch(previous + spent);
        }
        None => {}
    }
}

pub(crate) fn mode_changed(ctx: &ReducerContext, guid: u64, now: Timestamp, since: Option<i64>) {
    let air = ctx.db.game_breath_state();
    if let Some(mut row) = air.entity_guid().find(guid).filter(|r| r.draining) {
        change_clock(
            &mut row.remaining_air_micros,
            &mut row.last_evaluated,
            now,
            since,
        );
        let row = air.entity_guid().update(row);
        send_timer(ctx, &row, full_air(ctx, guid));
    }
    let magma = ctx.db.game_magma_state();
    if let Some(mut row) = magma.entity_guid().find(guid) {
        change_clock(
            &mut row.remaining_micros,
            &mut row.last_evaluated,
            now,
            since,
        );
        magma.entity_guid().update(row);
    }
    let fatigue = ctx.db.game_fatigue_state();
    if let Some(mut row) = fatigue.entity_guid().find(guid).filter(|r| r.in_deep_water) {
        change_clock(
            &mut row.remaining_micros,
            &mut row.last_evaluated,
            now,
            since,
        );
        let row = fatigue.entity_guid().update(row);
        crate::breath_relay::fatigue(
            ctx,
            guid,
            true,
            (row.remaining_micros / 1000) as u32,
            crate::fatigue::FULL_FATIGUE_MS,
        );
    }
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

#[table(accessor = game_breath_state, name = "volatile_game_breath_state")]
pub struct BreathState {
    #[primary_key]
    pub entity_guid: u64,
    pub remaining_air_micros: i64,
    pub last_evaluated: Timestamp,
    pub draining: bool,
}

impl BreathState {
    fn change_submersion(&mut self, submerged: bool, now: Timestamp, full: i64) -> bool {
        // Leave time on an unchanged timer for the scheduler to apply damage.
        if self.draining == submerged {
            return false;
        }
        let elapsed =
            now.to_micros_since_unix_epoch() - self.last_evaluated.to_micros_since_unix_epoch();
        self.remaining_air_micros =
            advance_mirror_timer(self.remaining_air_micros, full, self.draining, elapsed)
                .remaining_micros;
        self.last_evaluated = now;
        self.draining = submerged;
        true
    }

    fn tick(&mut self, now: Timestamp, full: i64) -> bool {
        let elapsed =
            now.to_micros_since_unix_epoch() - self.last_evaluated.to_micros_since_unix_epoch();
        let advanced =
            advance_mirror_timer(self.remaining_air_micros, full, self.draining, elapsed);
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

const MAGMA_DELAY: i64 = 1_000_000;
const FIRE: u8 = 4;

#[table(accessor = game_magma_state, name = "volatile_game_magma_state")]
pub struct MagmaState {
    #[primary_key]
    pub entity_guid: u64,
    pub remaining_micros: i64,
    pub last_evaluated: Timestamp,
}

crate::character_owned!(delete, fn sweep_delete_game_magma_state(ctx, character_guid) {
    ctx.db.game_magma_state().entity_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_magma_state());

fn update_magma(ctx: &ReducerContext, guid: u64, active: bool) {
    let states = ctx.db.game_magma_state();
    if !active {
        states.entity_guid().delete(guid);
    } else if states.entity_guid().find(guid).is_none() {
        states.insert(MagmaState {
            entity_guid: guid,
            remaining_micros: MAGMA_DELAY,
            last_evaluated: crate::time::now(ctx),
        });
    }
}

impl MagmaState {
    fn tick(&mut self, now: Timestamp) -> bool {
        let elapsed =
            now.to_micros_since_unix_epoch() - self.last_evaluated.to_micros_since_unix_epoch();
        let advanced = advance_mirror_timer(self.remaining_micros, MAGMA_DELAY, true, elapsed);
        self.remaining_micros = advanced.remaining_micros;
        self.last_evaluated = advanced.evaluated_at(now);
        advanced.pulse
    }
}

fn tick_magma(ctx: &ReducerContext, now: Timestamp) {
    let states = ctx.db.game_magma_state();
    let mut active: Vec<_> = states.iter().collect();
    active.sort_unstable_by_key(|state| state.entity_guid);
    for mut state in active {
        let guid = state.entity_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(eligible)
        else {
            states.entity_guid().delete(guid);
            continue;
        };
        if crate::gm::in_mode(ctx, guid) {
            continue;
        }
        let pulse = state.tick(now);
        states.entity_guid().update(state);
        if pulse {
            let rolled = 605 + ctx.random::<u32>() % 6;
            fire_damage(
                ctx,
                &unit,
                rolled,
                lyracore_protocol::messages::vanilla::EnvironmentalDamageType::Lava,
            );
        }
    }
}

pub(crate) fn fire_damage(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    rolled: u32,
    kind: lyracore_protocol::messages::vanilla::EnvironmentalDamageType,
) {
    if !eligible(unit)
        || unit.player_flags & lyracore_shared::constants::player_flags::GM != 0
        || crate::spell::immune_to_school(ctx, unit, FIRE)
    {
        return;
    }
    let guid = unit.guid;
    let after_resist =
        crate::spell::apply_resistance(ctx, guid, guid, FIRE, rolled as i32, 0).max(0) as u32;
    let damage =
        crate::spell::absorb_incoming(ctx, guid, guid, after_resist, FIRE, 0, false, |id| {
            ctx.db.game_world_entity().guid().find(id)
        });
    let hit =
        crate::combat::damage::environmental_hit(ctx, guid, damage, FIRE, |ctx, guid, damage| {
            crate::native::environment::damage_log(
                ctx,
                guid,
                kind,
                damage,
                after_resist.saturating_sub(damage),
                rolled.saturating_sub(after_resist),
            );
        });
    if hit == EnvironmentalHit::Hurt {
        crate::combat::wear_for_environmental_damage(ctx, guid, 1);
    }
}

#[test]
fn magma_pulses_after_one_second_then_every_two_seconds() {
    let at = Timestamp::from_micros_since_unix_epoch;
    let mut state = MagmaState {
        entity_guid: 1,
        remaining_micros: MAGMA_DELAY,
        last_evaluated: at(0),
    };
    assert!(!state.tick(at(999_999)));
    assert!(state.tick(at(1_000_000)));
    assert!(!state.tick(at(2_999_999)));
    assert!(state.tick(at(3_000_000)));
}

pub(crate) fn clear(ctx: &ReducerContext, guid: u64) {
    update_magma(ctx, guid, false);
    clear_air(ctx, guid);
}

fn clear_air(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_breath_state().entity_guid().delete(guid) {
        crate::breath_relay::stop(ctx, guid);
    }
}

pub(crate) fn update_environment(ctx: &ReducerContext, mover: &WorldEntity) {
    if !crate::fatigue::feels_fatigue(mover) {
        return;
    }
    let at = crate::world::position(ctx, mover);
    let liquid = crate::terrain::liquid_at(ctx, mover.map_id, at);
    let Some(liquid) = liquid else {
        let guid = mover.guid;
        special::ask(ctx, guid, special::CHANNELS | special::AURA, || {
            crate::spell::interrupt_for_water(ctx, guid, false);
        });
        special::ask(ctx, guid, special::LIQUID, || clear(ctx, guid));
        special::ask(ctx, guid, special::FATIGUE, || {
            crate::fatigue::clear(ctx, guid);
        });
        return;
    };
    let height = crate::combat::reach::collision_height(ctx, mover);
    crate::spell::interrupt_for_water(ctx, mover.guid, swimming_depth(at.z, liquid.level, height));
    update_magma(ctx, mover.guid, liquid.magma && eligible(mover));
    if eligible(mover) {
        update_breath_edge(
            ctx,
            mover.guid,
            crate::terrain::is_submerged(at.z, Some(liquid.level), height),
        );
    }
    let deep = liquid.deep
        && mover.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT == 0
        && !crate::taxi::is_in_flight(ctx, mover.guid);
    crate::fatigue::update_fatigue_edge(ctx, mover, deep);
}

fn update_breath_edge(ctx: &ReducerContext, guid: u64, submerged: bool) {
    // An unlimited supply sends a running mirror timer into recovery.
    let submerged =
        submerged && !crate::spell::auras_on(ctx, guid).any(|aura| water_breathing(&aura));
    let states = ctx.db.game_breath_state();
    let now = crate::time::now(ctx);
    let current = states.entity_guid().find(guid);
    if current.as_ref().is_some_and(|state| state.draining) == submerged {
        return;
    }
    let full = full_air(ctx, guid);
    let state = match current {
        None => states.insert(BreathState {
            entity_guid: guid,
            remaining_air_micros: full,
            last_evaluated: now,
            draining: true,
        }),
        Some(mut state) => {
            if state.draining && !submerged && crate::gm::in_mode(ctx, guid) {
                state.last_evaluated = now;
            }
            if !state.change_submersion(submerged, now, full) {
                return;
            }
            if !submerged && state.remaining_air_micros == full {
                clear_air(ctx, guid);
                return;
            }
            states.entity_guid().update(state)
        }
    };
    send_timer(ctx, &state, full);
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
    tick_magma(ctx, now);
    let mut active: Vec<BreathState> = states.iter().collect();
    active.sort_unstable_by_key(|state| state.entity_guid);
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
        if state.draining && crate::gm::in_mode(ctx, entity_guid) {
            continue;
        }
        let full = full_air(ctx, entity_guid);
        let pulse = state.tick(now, full);
        if !state.draining && state.remaining_air_micros == full {
            clear_air(ctx, entity_guid);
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
    fn swim_depth_excludes_shallow_liquid_and_dry_ground() {
        assert!(!swimming_depth(1.0, 0.0, 2.0));
        assert!(!swimming_depth(0.0, 1.5, 2.0));
        assert!(swimming_depth(0.0, 1.51, 2.0));
    }

    #[test]
    fn swim_depth_tracks_the_scaled_model_and_excludes_the_exact_threshold() {
        assert!(!swimming_depth(8.5, 10.0, 2.0));
        assert!(swimming_depth(8.49, 10.0, 2.0));
        assert!(swimming_depth(9.0, 10.0, 1.0));
        assert!(!swimming_depth(8.0, 10.0, 3.0));
    }

    #[test]
    fn swimming_between_ticks_does_not_postpone_drowning() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut state = BreathState {
            entity_guid: 1,
            remaining_air_micros: 500_000,
            last_evaluated: at(0),
            draining: true,
        };
        assert!(!state.change_submersion(true, at(600_000), FULL_AIR_MICROS));
        assert!(state.tick(at(1_000_000), FULL_AIR_MICROS));
        assert!(!state.change_submersion(true, at(1_500_000), FULL_AIR_MICROS));
        assert!(!state.tick(at(2_000_000), FULL_AIR_MICROS));
        assert!(!state.change_submersion(true, at(2_500_000), FULL_AIR_MICROS));
        assert!(state.tick(at(3_000_000), FULL_AIR_MICROS));
        assert!(state.change_submersion(false, at(3_500_000), FULL_AIR_MICROS));
        assert!(!state.tick(at(6_000_000), FULL_AIR_MICROS));
        assert!(state.remaining_air_micros > 0);
    }

    #[test]
    fn draining_to_zero_pulses_once_even_when_late() {
        assert!(!advance_mirror_timer(200_000, FULL_AIR_MICROS, true, 199_999).pulse);
        for elapsed in [200_000, 300_000, 20_000_000] {
            let expired = advance_mirror_timer(200_000, FULL_AIR_MICROS, true, elapsed);
            assert_eq!(expired.remaining_micros, 0);
            assert!(expired.pulse);
            assert_eq!(expired.carry_micros, 0);
        }
    }

    #[test]
    fn empty_bar_accumulates_short_updates_and_preserves_late_time() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut last = at(0);
        let mut air = 1_000_000;
        change_clock(&mut air, &mut last, at(400_000), None);
        change_clock(&mut air, &mut last, at(60_400_000), Some(400_000));
        assert_eq!((air, last), (600_000, at(60_400_000)));
        air = 0;
        change_clock(&mut air, &mut last, at(61_400_000), None);
        change_clock(&mut air, &mut last, at(91_400_000), Some(61_400_000));
        assert_eq!(last, at(90_400_000));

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
            let advanced = advance_mirror_timer(0, FULL_AIR_MICROS, true, now - last);
            assert_eq!(advanced.pulse, expected);
            last = advanced
                .evaluated_at(Timestamp::from_micros_since_unix_epoch(now))
                .to_micros_since_unix_epoch();
        }
    }

    #[test]
    fn refill_clears_pulse_time_and_clamps_to_full() {
        let refill = advance_mirror_timer(0, FULL_AIR_MICROS, false, 3_000_000);
        assert_eq!(refill.remaining_micros, 30_000_000);
        assert!(!refill.pulse);
        assert_eq!(refill.carry_micros, 0);
        assert_eq!(
            advance_mirror_timer(54_000_000, FULL_AIR_MICROS, false, 2_000_000).remaining_micros,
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
        assert!(state.change_submersion(false, at(1_000_000), FULL_AIR_MICROS));
        assert_eq!(state.remaining_air_micros, 3_000_000);
        assert!(state.change_submersion(true, at(1_500_000), FULL_AIR_MICROS));
        assert_eq!(state.remaining_air_micros, 8_000_000);
        assert!(state.tick(at(9_500_000), FULL_AIR_MICROS));
    }

    #[test]
    fn drowning_rounds_down_before_adding_the_level_roll() {
        assert_eq!(mirror_timer_damage(101, 1, 42), 20);
        assert_eq!(mirror_timer_damage(101, 60, 59), 79);
    }
}
