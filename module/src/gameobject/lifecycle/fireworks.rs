//! Cheer Speaker, vmangos d9173eca fireworks_show.cpp. Realm Clock hours are UTC.
use super::*;
use spacetimedb::rand::Rng;

const SECOND: u64 = 1_000_000;

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Default, PartialEq, Eq)]
pub struct Show {
    started: bool,
    midnight_cheered: bool,
    cheer: bool,
}

impl Show {
    // A speaker appearing mid-show skips the opening cheer.
    fn step(&mut self, seconds: u64, active: bool) -> bool {
        let at = seconds % 3600;
        let cheer = std::mem::take(&mut self.cheer);
        if self.started && at >= 600 {
            self.started = false;
            self.cheer = true;
        } else if active && !self.started && at < 600 && (at == 0 || !at.is_multiple_of(60)) {
            self.started = true;
            self.cheer = at == 0;
        }
        if active && seconds % 86400 == 630 && !self.midnight_cheered {
            self.midnight_cheered = true;
            self.cheer = true;
        }
        cheer
    }

    pub(super) fn pulse(mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        let was_started = self.started;
        if self.step(now / SECOND, crate::game_events::running(ctx, 6)) {
            crate::native::object::sound(ctx, go.guid, 8571 + ctx.random::<u32>() % 4);
        }
        let delay = if self.started && was_started {
            let remaining = 600 * SECOND - now % (3600 * SECOND);
            ctx.rng().gen_range(SECOND..=2 * SECOND).min(remaining)
        } else {
            SECOND
        };
        schedule(ctx, go.guid, ObjectAction::Fireworks(self), delay);
    }
}

#[test]
fn speakers_cheer_at_show_boundaries_and_once_after_midnight() {
    let mut show = Show::default();
    assert!(!show.step(0, false));
    assert!(!show.step(0, true));
    assert!(show.step(1, true));
    assert!(!show.step(599, true));
    assert!(!show.step(600, false));
    assert!(show.step(601, false));
    assert!(!show.step(630, true));
    assert!(show.step(631, true));
    assert!(!show.step(632, true));

    let mut late = Show::default();
    assert!(!late.step(123, true));
    assert!(!late.step(124, true));
    assert!(!late.step(600, true));
    assert!(late.step(601, true));
}
