//! Creatures that nobody can see hold their pulses: see docs/schema.md#sleeping-auras.

use lyracore_shared::spell::taxonomy::{harms_units, A_FLAG, A_PERIODIC_SELF_TRIGGER};
use spacetimedb::ReducerContext;

use super::{area_aura, ground_area, scheduler, scripted_aura, source_behavior};
use crate::creatures::tick::AwakeCells;
use crate::{game_aura, game_spell_effect, game_world_entity, Aura};

/// Holds the pulses of creatures in sleeping cells and gives back those in awake ones. It asks for
/// each of them on every pass, so a wake that one pass misses counts on the next.
pub(super) fn follow(ctx: &ReducerContext, now_micros: i64) {
    let cells = std::cell::LazyCell::new(|| AwakeCells::read(ctx));
    let ticking = ctx.db.game_aura().by_next_tick();
    let own: Vec<Aura> = ticking
        .filter(..0i64)
        .chain(ticking.filter(1i64..))
        .filter(|aura| aura.caster_guid == aura.target_guid)
        .filter(|aura| lyracore_shared::guid::high(aura.target_guid) != 0)
        .collect();
    for mut aura in own {
        let held = aura.next_tick_micros < 0;
        if held != cells.cover(ctx, aura.target_guid) || (!held && !may_sleep(ctx, &aura)) {
            continue;
        }
        aura.next_tick_micros = if held {
            next_beat(-aura.next_tick_micros, aura.period_ms, now_micros)
        } else {
            -aura.next_tick_micros
        };
        aura.update(ctx);
    }
}

/// Starts the area Aura pass again when it has stopped and one of its sources is awake. The creature
/// tick calls it, because only that tick finds a cell awake.
pub(crate) fn resume_area_auras(ctx: &ReducerContext) {
    let cells = std::cell::LazyCell::new(|| AwakeCells::read(ctx));
    if area_aura::any_awake(ctx, |unit| cells.contains(ctx, unit)) {
        scheduler::arm_ground_area_tick(ctx);
    }
}

/// Whether nobody can miss the Aura's ticks: each only strikes enemies around the creature, or does
/// nothing. A pulse that changes the creature itself goes on, because a player can find it changed.
fn may_sleep(ctx: &ReducerContext, aura: &Aura) -> bool {
    let harmless_unseen = match aura.eff_kind {
        A_PERIODIC_SELF_TRIGGER => {
            let mut pulse = ctx
                .db
                .game_spell_effect()
                .by_spell()
                .filter(aura.eff_p1 as u32)
                .peekable();
            pulse.peek().is_some() && pulse.all(|effect| harms_units(effect.target))
        }
        A_FLAG => {
            !scripted_aura::periodic(aura)
                && source_behavior::channel_range_target(aura)
                    .is_none_or(|target| target == aura.caster_guid)
        }
        _ => false,
    };
    let wild = || {
        let unit = ctx.db.game_world_entity().guid().find(aura.target_guid);
        unit.is_some_and(|unit| area_aura::no_character_owns(ctx, &unit))
    };
    harmless_unseen && wild() && !ground_area::gave(ctx, aura.id)
}

/// The first tick after `now` on the beat of `due`.
fn next_beat(due: i64, period_ms: u32, now: i64) -> i64 {
    let period = i64::from(period_ms.max(1)) * 1000;
    if due > now {
        due
    } else {
        due + ((now - due) / period + 1) * period
    }
}

#[cfg(test)]
mod tests {
    use super::next_beat;

    #[test]
    fn a_pulse_keeps_its_beat_and_deals_no_missed_tick() {
        assert_eq!(next_beat(5_000_000, 3_000, 4_000_000), 5_000_000);
        assert_eq!(next_beat(5_000_000, 3_000, 5_000_000), 8_000_000);
        assert_eq!(next_beat(5_000_000, 3_000, 7_999_999), 8_000_000);
        assert_eq!(next_beat(5_000_000, 3_000, 605_000_001), 608_000_000);
    }
}
