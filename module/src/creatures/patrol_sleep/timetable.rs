//! Where a leader is on its route at a given time, as a ship's timetable says for the ship.

use crate::creatures::ai::{leg_in_flight, wait_ends_ms, LONGEST_LEG_MS};
use crate::creatures::cycle::{Point, Waypoint};

/// A sleeping leader that stands further than this from its timetable is not on its route.
const OFF_ROUTE_YD: f32 = 15.0;

struct Stop {
    id: u64,
    at: Point,
    facing: Option<f32>,
    wait_ms: u32,
    runs: bool,
    arrive_ms: u64,
}

/// The box around a route.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    low: (f32, f32),
    high: (f32, f32),
}

impl Bounds {
    /// Whether the route comes within `yards` of the point at any time.
    pub(super) fn reach(&self, x: f32, y: f32, yards: f32) -> bool {
        (self.low.0 - yards..=self.high.0 + yards).contains(&x)
            && (self.low.1 - yards..=self.high.1 + yards).contains(&y)
    }
}

pub(super) struct Timetable {
    stops: Vec<Stop>,
    period_ms: u64,
    /// Some stop changes the gait, so waking has to set it.
    pub(super) sets_gait: bool,
    pub(super) bounds: Bounds,
}

/// The leader's cursor as its unit row holds it: the next point, and when it leaves the one before.
/// The time counts on the wrapping clock of `leg_ends_ms`. A sleep of 49 days shifts the phase only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cursor {
    pub(super) next: u64,
    pub(super) leaves_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub(super) at: Point,
    /// The way of travel, which places the followers.
    pub(super) heading: f32,
    pub(super) facing: f32,
    /// The last point reached, and how far along the straight line to the next one.
    pub(super) reached: (u64, Point),
    pub(super) to: Point,
    pub(super) walked_yd: f32,
    pub(super) runs: bool,
    pub(super) cursor: Cursor,
}

/// The two gaits in yards per second.
#[derive(Clone, Copy)]
pub(super) struct Pace {
    pub(super) walk: f32,
    pub(super) run: f32,
}

fn yards(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y).hypot(a.z - b.z)
}

impl Timetable {
    /// `gaits` holds what the script of each point sets: running, walking or nothing.
    pub(super) fn build(
        route: &[Waypoint],
        gaits: &[Option<bool>],
        runs_now: bool,
        pace: Pace,
    ) -> Option<Self> {
        if route.len() < 2 || pace.walk <= 0.0 || pace.run <= 0.0 {
            return None;
        }
        // The gait of the last point carries over to the first.
        let mut runs = gaits
            .iter()
            .rev()
            .find_map(|gait| *gait)
            .unwrap_or(runs_now);
        let mut clock = 0;
        let mut stops = Vec::with_capacity(route.len());
        for (i, wp) in route.iter().enumerate() {
            runs = gaits[i].unwrap_or(runs);
            let wait_ms = wp.wait_ms.min(LONGEST_LEG_MS);
            stops.push(Stop {
                id: wp.id,
                at: wp.at,
                facing: wp.facing,
                wait_ms,
                runs,
                arrive_ms: clock,
            });
            let speed = if runs { pace.run } else { pace.walk };
            let leg = yards(wp.at, route[(i + 1) % route.len()].at) / speed;
            clock += u64::from(wait_ms) + (leg * 1000.0) as u64;
        }
        let bound = |pick: fn(&Waypoint) -> f32, best: fn(f32, f32) -> f32| {
            route.iter().map(pick).reduce(best).unwrap_or_default()
        };
        (clock > 0).then_some(Self {
            stops,
            period_ms: clock,
            sets_gait: gaits.iter().any(Option::is_some),
            bounds: Bounds {
                low: (bound(|wp| wp.at.x, f32::min), bound(|wp| wp.at.y, f32::min)),
                high: (bound(|wp| wp.at.x, f32::max), bound(|wp| wp.at.y, f32::max)),
            },
        })
    }

    /// The point before `next`, and how long the way from it takes.
    fn leg_to(&self, next: u64) -> Option<(usize, u64)> {
        let to = self.stops.iter().position(|stop| stop.id == next)?;
        let from = (to + self.stops.len() - 1) % self.stops.len();
        let due = if to == 0 {
            self.period_ms
        } else {
            self.stops[to].arrive_ms
        };
        Some((from, due - self.leaves(from)))
    }

    fn leaves(&self, stop: usize) -> u64 {
        self.stops[stop].arrive_ms + u64::from(self.stops[stop].wait_ms)
    }

    pub(super) fn place(&self, cursor: Cursor, now_ms: u32) -> Option<Place> {
        let (from, _) = self.leg_to(cursor.next)?;
        let rest = cursor.leaves_ms.wrapping_sub(now_ms);
        let time = if rest <= self.stops[from].wait_ms {
            self.leaves(from) - u64::from(rest)
        } else {
            self.leaves(from) + u64::from(now_ms.wrapping_sub(cursor.leaves_ms))
        } % self.period_ms;
        Some(self.at_time(time, now_ms))
    }

    fn at_time(&self, time: u64, now_ms: u32) -> Place {
        let count = self.stops.len();
        let i = self.stops.partition_point(|stop| stop.arrive_ms <= time) - 1;
        let (here, next) = (&self.stops[i], &self.stops[(i + 1) % count]);
        let toward = |a: Point, b: Point| (b.y - a.y).atan2(b.x - a.x);
        let leaves = self.leaves(i);
        let cursor = Cursor {
            next: next.id,
            leaves_ms: if time <= leaves {
                wait_ends_ms(now_ms, (leaves - time) as u32)
            } else {
                now_ms.wrapping_sub((time - leaves) as u32)
            },
        };
        let (at, heading, facing, walked_yd) = if time <= leaves {
            let heading = toward(self.stops[(i + count - 1) % count].at, here.at);
            (here.at, heading, here.facing.unwrap_or(heading), 0.0)
        } else {
            let due = if i + 1 == count {
                self.period_ms
            } else {
                next.arrive_ms
            };
            let share = (time - leaves) as f32 / (due - leaves) as f32;
            let mix = |a: f32, b: f32| a + (b - a) * share;
            let at = Point {
                x: mix(here.at.x, next.at.x),
                y: mix(here.at.y, next.at.y),
                z: mix(here.at.z, next.at.z),
            };
            let heading = toward(here.at, next.at);
            let walked = (at.x - here.at.x).hypot(at.y - here.at.y);
            (at, heading, heading, walked)
        };
        Place {
            at,
            heading,
            facing,
            reached: (here.id, here.at),
            to: next.at,
            walked_yd,
            runs: here.runs,
            cursor,
        }
    }

    /// The cursor of a leader that stands or walks at `at`, or `None` while it is off its route.
    /// `leg_ends_ms` is the end of its wait when it has no leg.
    pub(super) fn cursor(
        &self,
        next: u64,
        at: Point,
        walks: bool,
        leg_ends_ms: u32,
        now_ms: u32,
    ) -> Option<Cursor> {
        let (from, leg_ms) = self.leg_to(next)?;
        let left_ms = leg_ends_ms.wrapping_sub(now_ms);
        let rests =
            !walks && leg_in_flight(now_ms, leg_ends_ms) && left_ms <= self.stops[from].wait_ms;
        let leaves_ms = if rests {
            leg_ends_ms
        } else {
            let to = self.stops.iter().find(|stop| stop.id == next)?.at;
            let whole = yards(self.stops[from].at, to);
            let left = (yards(at, to) / whole.max(f32::EPSILON)).min(1.0);
            now_ms.wrapping_sub(((1.0 - left) * leg_ms as f32) as u32)
        };
        let cursor = Cursor { next, leaves_ms };
        let place = self.place(cursor, now_ms)?;
        ((place.at.x - at.x).hypot(place.at.y - at.y) < OFF_ROUTE_YD).then_some(cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACE: Pace = Pace {
        walk: 2.5,
        run: 5.0,
    };

    fn stop(id: u64, x: f32, y: f32, wait_ms: u32) -> Waypoint {
        Waypoint {
            wait_ms,
            facing: (wait_ms != 0).then_some(1.0),
            ..Waypoint::passing(id, Point { x, y, z: 0.0 })
        }
    }

    /// 100 yards out in 40 s, 8 s of rest, and 40 s back.
    fn there_and_back(gaits: [Option<bool>; 2]) -> Timetable {
        let route = [stop(4, 0.0, 0.0, 0), stop(7, 100.0, 0.0, 8_000)];
        Timetable::build(&route, &gaits, false, PACE).unwrap()
    }

    #[test]
    fn a_sleeping_leader_walks_waits_and_starts_over() {
        let table = there_and_back([None, None]);
        let cursor = Cursor {
            next: 7,
            leaves_ms: 1_000,
        };
        let at = |now| table.place(cursor, now).unwrap();
        assert_eq!((at(1_000).at.x, at(21_000).at.x), (0.0, 50.0));
        assert_eq!((at(21_000).walked_yd, at(21_000).cursor), (50.0, cursor));
        let waits = at(43_000);
        assert_eq!((waits.at.x, waits.facing, waits.reached.0), (100.0, 1.0, 7));
        // Followers keep the way of travel while their leader faces elsewhere.
        assert_eq!(waits.heading, 0.0);
        assert_eq!((waits.cursor.next, waits.cursor.leaves_ms), (4, 49_000));
        assert_eq!(at(69_000).at.x, 50.0);
        assert_eq!(at(1_000 + 88_000 * 3 + 20_000).at.x, 50.0);
    }

    #[test]
    fn the_place_does_not_depend_on_where_the_sleep_was_cut() {
        let table = there_and_back([None, None]);
        let start = Cursor {
            next: 7,
            leaves_ms: u32::MAX - 5_000,
        };
        for step in 1..400u32 {
            let now = start.leaves_ms.wrapping_add(step * 333);
            let place = table.place(start, now).unwrap();
            assert_eq!(table.place(place.cursor, now).unwrap(), place);
            let later = now.wrapping_add(61_000);
            assert_eq!(table.place(place.cursor, later), table.place(start, later));
        }
    }

    #[test]
    fn a_sleep_across_the_clock_wrap_keeps_walks_and_waits_apart() {
        let table = there_and_back([None, None]);
        let start = Cursor {
            next: 7,
            leaves_ms: 0u32.wrapping_sub(44_000),
        };
        let at = |now| table.place(start, now).unwrap();
        // The rest lasts from 4 s before the wrap to 4 s after it.
        for (now, x, waits) in [
            (0u32.wrapping_sub(24_000), 50.0, false),
            (0u32.wrapping_sub(2_000), 100.0, true),
            (0, 100.0, true),
            (2_000, 100.0, true),
            (24_000, 50.0, false),
        ] {
            let place = at(now);
            assert_eq!(place.at.x, x, "at {now}");
            assert_eq!(leg_in_flight(now, place.cursor.leaves_ms), waits, "{now}");
        }
    }

    #[test]
    fn a_rest_that_ends_as_the_clock_reads_zero_still_runs() {
        let table = there_and_back([None, None]);
        let start = Cursor {
            next: 7,
            leaves_ms: 0u32.wrapping_sub(48_000),
        };
        let now = 0u32.wrapping_sub(3_000);
        let place = table.place(start, now).unwrap();
        assert_eq!((place.at.x, place.cursor.leaves_ms), (100.0, 1));
        assert!(leg_in_flight(now, place.cursor.leaves_ms));
        // Zero in the row of an awake leader is no wait.
        let at = Point {
            x: 100.0,
            y: 0.0,
            z: 0.0,
        };
        let cursor = table.cursor(4, at, false, 0, now).unwrap();
        assert_eq!(cursor.leaves_ms, now);
    }

    #[test]
    fn a_sleep_of_thirty_days_ends_on_the_timetable() {
        const DAYS_MS: u32 = 30 * 24 * 60 * 60 * 1000;
        let table = there_and_back([None, None]);
        for leaves_ms in [1_000, u32::MAX / 2, u32::MAX - 5_000] {
            let start = Cursor { next: 7, leaves_ms };
            // Thirty days are 29,454 rounds and 48 s, the end of the rest.
            let before = leaves_ms.wrapping_add(DAYS_MS - 5_000);
            let rests = table.place(start, before).unwrap();
            assert_eq!(rests.at.x, 100.0);
            assert_eq!(rests.cursor.leaves_ms.wrapping_sub(before), 5_000);
            assert!(leg_in_flight(before, rests.cursor.leaves_ms));
            let after = leaves_ms.wrapping_add(DAYS_MS + 20_000);
            let walks = table.place(start, after).unwrap();
            assert_eq!(walks.at.x, 50.0);
            assert!(!leg_in_flight(after, walks.cursor.leaves_ms));
        }
    }

    #[test]
    fn a_wait_is_as_long_as_that_of_an_awake_leader() {
        let route = [stop(4, 0.0, 0.0, 0), stop(7, 100.0, 0.0, u32::MAX)];
        let table = Timetable::build(&route, &[None; 2], false, PACE).unwrap();
        let place = table.at_time(40_000, 7);
        assert_eq!(place.cursor.leaves_ms, wait_ends_ms(7, u32::MAX));
        assert!(leg_in_flight(7, place.cursor.leaves_ms));
    }

    #[test]
    fn falling_asleep_keeps_the_place_and_the_rest_of_the_wait() {
        let table = there_and_back([None, None]);
        let at = |x, y| Point { x, y, z: 0.0 };
        let walking = table.cursor(7, at(30.0, 2.0), true, 0, 100_000).unwrap();
        let place = table.place(walking, 100_000).unwrap();
        assert!((place.at.x - 30.0).abs() < 0.2, "{place:?}");
        let between_steps = table.cursor(7, at(30.0, 2.0), false, 99_000, 100_000);
        assert_eq!(between_steps, Some(walking));
        let resting = table.cursor(4, at(100.0, 0.0), false, 103_000, 100_000);
        let place = table.place(resting.unwrap(), 100_000).unwrap();
        assert_eq!((place.at.x, place.cursor.leaves_ms), (100.0, 103_000));
        assert_eq!(
            table.cursor(7, at(30.0, 40.0), true, 0, 100_000),
            None,
            "a leader on its way back from a fight stays awake"
        );
        assert_eq!(table.cursor(9, at(0.0, 0.0), true, 0, 0), None);
    }

    #[test]
    fn a_script_that_sets_the_gait_holds_until_the_next_one_does() {
        let table = there_and_back([Some(true), None]);
        assert_eq!(table.period_ms, 20_000 + 8_000 + 20_000);
        let table = there_and_back([Some(true), Some(false)]);
        assert_eq!(table.period_ms, 20_000 + 8_000 + 40_000);
        let place = |time| table.at_time(time, 0);
        assert!(place(10_000).runs && !place(24_000).runs && table.sets_gait);
    }

    #[test]
    fn a_route_without_length_has_no_timetable() {
        let one = [stop(4, 0.0, 0.0, 0)];
        assert!(Timetable::build(&one, &[None], false, PACE).is_none());
        let same = [stop(4, 0.0, 0.0, 0), stop(7, 0.0, 0.0, 0)];
        assert!(Timetable::build(&same, &[None; 2], false, PACE).is_none());
    }
}
