//! Cheer Speaker, vmangos d9173eca fireworks_show.cpp. Realm Clock hours are UTC.
use super::positions::positions;
use super::*;
use spacetimedb::rand::{seq::SliceRandom, Rng};

const ALL: &[u32] = &[
    180703, 180704, 180707, 180708, 180720, 180721, 180722, 180723, 180724, 180725, 180726, 180727,
    180728, 180729, 180730, 180731, 180736, 180737, 180738, 180739, 180740, 180741, 180733,
];
const BIG: &[u32] = &[
    180707, 180708, 180722, 180723, 180725, 180726, 180729, 180731, 180737, 180739, 180741, 180733,
];
const SECOND: u64 = 1_000_000;

#[derive(spacetimedb::SpacetimeType, Clone, Debug, Default, PartialEq, Eq)]
pub struct Show {
    started: bool,
    big: bool,
    cheer: bool,
    shots: u8,
}

impl Show {
    // A speaker appearing mid-show starts firing without the opening cheer.
    fn step(&mut self, seconds: u64, active: bool) -> (bool, u8) {
        let at = seconds % 3600;
        let cheer = std::mem::take(&mut self.cheer);
        let mut shots = std::mem::take(&mut self.shots);
        if self.started && at >= 600 {
            self.started = false;
            self.cheer = true;
            shots = 0;
        } else if active && !self.started && at < 600 && (at == 0 || !at.is_multiple_of(60)) {
            self.started = true;
            self.cheer = at == 0;
        }
        if active && seconds % 86400 == 630 && !self.big {
            self.big = true;
            self.cheer = true;
            self.shots = 10;
        }
        if self.started {
            self.shots = 1;
        }
        (cheer, shots)
    }

    pub(super) fn pulse(mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        let (cheer, shots) = self.step(now / SECOND, crate::game_events::running(ctx, 6));
        if cheer {
            crate::native::object::sound(ctx, go.guid, 8571 + ctx.random::<u32>() % 4);
        }
        if shots != 0 {
            let zone = crate::terrain::zone_id_at_height(ctx, go.map_id, go.x, go.y, go.z)
                .unwrap_or_default();
            let launches = positions(zone);
            let ids = if self.big { BIG } else { ALL };
            let mut rng = ctx.rng();
            for _ in 0..shots {
                let Some(&[x, y, z, o]) = launches.choose(&mut rng) else {
                    break;
                };
                let rocket = script::ObjectSummon {
                    entry: *ids.choose(&mut rng).unwrap(),
                    seconds: 1,
                    x_bits: x.to_bits(),
                    y_bits: y.to_bits(),
                    z_bits: z.to_bits(),
                    orientation_bits: o.to_bits(),
                };
                let rotation = [0., 0., rng.gen_range(-1.0..=1.0), rng.gen_range(-1.0..=1.0)];
                if let Ok(object) = rocket.place_rotated(ctx, go.guid, rotation) {
                    let _ = remove_from_script(ctx, &object);
                }
            }
        }
        let delay = if self.started && shots > 0 {
            let remaining = 600 * SECOND - now % (3600 * SECOND);
            ctx.rng().gen_range(SECOND..=2 * SECOND).min(remaining)
        } else {
            SECOND
        };
        schedule(ctx, go.guid, ObjectAction::Fireworks(self), delay);
    }
}

#[test]
fn speakers_cheer_at_the_edges_and_fire_ten_big_rockets_after_midnight() {
    let mut show = Show::default();
    assert_eq!(show.step(0, false), (false, 0));
    assert_eq!(show.step(0, true), (false, 0));
    assert_eq!(show.step(1, true), (true, 1));
    assert_eq!(show.step(599, true), (false, 1));
    assert_eq!(show.step(600, false), (false, 0));
    assert_eq!(show.step(601, false), (true, 0));
    assert_eq!(show.step(630, true), (false, 0));
    assert_eq!(show.step(631, true), (true, 10));
    assert_eq!(show.step(632, true), (false, 0));
    let mut late = Show::default();
    assert_eq!(late.step(123, true), (false, 0));
    assert_eq!(late.step(124, true), (false, 1));
    assert_eq!(positions(1637), positions(14));
    assert!(positions(490).is_empty());
    assert!(BIG.iter().all(|id| ALL.contains(id)));
}
