//! Bodies of one block side by side, so that a scan compares eight of them at a time.

use crate::aoi::passes;

const WIDTH: usize = 8;
/// Beyond every map, so that an empty place is never near.
const NOWHERE: f32 = 1e9;
/// Quarter yards, rounded up.
const REACH_SCALE: f32 = 4.;
const NUMBER_BITS: u32 = 20;
const REACH_BITS: u32 = 8;
pub(super) const MOST_BODIES: usize = 1 << NUMBER_BITS;
pub(super) const LONGEST_REACH_YD: f32 = ((1 << REACH_BITS) - 1) as f32 / REACH_SCALE;

/// The number of a body, how far its leg takes it from its place in the lane, and [`Kind`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Word(u32);

impl Word {
    /// Something other than range can decide who sees the body.
    pub(crate) const HIDES: u32 = 1 << 28;
    pub(crate) const CHARACTER: u32 = 1 << 29;
    pub(crate) const WALKS: u32 = 1 << 30;

    pub(super) fn new(number: u32, reach_yd: f32, kinds: u32) -> Self {
        let reach = (reach_yd * REACH_SCALE).ceil() as u32;
        Self(number | reach << NUMBER_BITS | kinds)
    }

    pub(crate) fn number(self) -> u32 {
        self.0 & (MOST_BODIES as u32 - 1)
    }

    pub(crate) fn reach_yd(self) -> f32 {
        (self.0 >> NUMBER_BITS & ((1 << REACH_BITS) - 1)) as f32 / REACH_SCALE
    }

    /// The same body under the number 0.
    #[cfg(feature = "conformance_test_fixture")]
    pub(super) fn unnumbered(self) -> Self {
        Self(self.0 & !(MOST_BODIES as u32 - 1))
    }

    pub(crate) fn is(self, kind: u32) -> bool {
        self.0 & kind != 0
    }
}

/// Where a body stands in a lane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stand {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) radius: f32,
    pub(crate) word: Word,
}

#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub(crate) struct Lane {
    x: [f32; WIDTH],
    y: [f32; WIDTH],
    radius: [f32; WIDTH],
    word: [Word; WIDTH],
    /// The last change of each body as [`passes::tick`] counts, or [`passes::TESTED`].
    changed: [u32; WIDTH],
}

const EMPTY: Lane = Lane {
    x: [NOWHERE; WIDTH],
    y: [NOWHERE; WIDTH],
    radius: [0.; WIDTH],
    word: [Word(0); WIDTH],
    changed: [passes::TESTED; WIDTH],
};

/// The two ends of a step, and which pairs of bodies cannot change between them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edges {
    pub(crate) from: (f32, f32),
    pub(crate) to: (f32, f32),
    /// Nearer than this and the radius of the body, a pair holds a Grant.
    pub(crate) near: f32,
    /// Farther than this and the radius of the body, none does.
    pub(crate) far: f32,
    /// A body that changed later can hold any Grant.
    pub(crate) since: u32,
}

impl Edges {
    pub(super) fn never_near(self) -> Self {
        Self {
            near: f32::NEG_INFINITY,
            ..self
        }
    }
}

/// The lanes of one group of bodies. They have no holes.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Run {
    first: u32,
    lanes: u32,
    pub(super) bodies: u32,
}

#[derive(Default)]
pub(crate) struct Lanes {
    lanes: Vec<Lane>,
    /// The first lanes of free pieces of 1, 2, 4 and more lanes.
    free: Vec<Vec<u32>>,
}

impl Lanes {
    pub(crate) fn of(&self, run: Run) -> &[Lane] {
        let first = run.first as usize;
        &self.lanes[first..first + (run.bodies as usize).div_ceil(WIDTH)]
    }

    pub(super) fn get(&self, run: Run, slot: u32) -> Stand {
        let lane = &self.lanes[run.first as usize + slot as usize / WIDTH];
        let at = slot as usize % WIDTH;
        Stand {
            x: lane.x[at],
            y: lane.y[at],
            radius: lane.radius[at],
            word: lane.word[at],
        }
    }

    pub(super) fn changed(&self, run: Run, slot: u32) -> u32 {
        self.lanes[run.first as usize + slot as usize / WIDTH].changed[slot as usize % WIDTH]
    }

    pub(super) fn set_changed(&mut self, run: Run, slot: u32, changed: u32) {
        let lane = &mut self.lanes[run.first as usize + slot as usize / WIDTH];
        lane.changed[slot as usize % WIDTH] = changed;
    }

    /// Which bodies of some runs a step leaves open, as the number of a lane and its bits. Nothing here
    /// waits for an answer, so the processor loads the lanes at the same time.
    pub(super) fn unsettled(&self, runs: &[Run], edges: &Edges, open: &mut Vec<(u32, u32)>) {
        for run in runs {
            let lanes = (run.first..).zip(self.of(*run));
            open.extend(lanes.map(|(at, lane)| (at, lane.unsettled(edges))));
        }
    }

    pub(super) fn words(&self, open: &[(u32, u32)], mut each: impl FnMut(Word)) {
        for &(lane, mut bits) in open {
            while bits != 0 {
                each(self.lanes[lane as usize].word[bits.trailing_zeros() as usize]);
                bits &= bits - 1;
            }
        }
    }

    pub(super) fn set(&mut self, run: Run, slot: u32, stand: Stand) {
        let lane = &mut self.lanes[run.first as usize + slot as usize / WIDTH];
        let at = slot as usize % WIDTH;
        lane.x[at] = stand.x;
        lane.y[at] = stand.y;
        lane.radius[at] = stand.radius;
        lane.word[at] = stand.word;
    }

    /// Returns the slot.
    pub(super) fn push(&mut self, run: &mut Run, stand: Stand) -> u32 {
        if run.bodies as usize == run.lanes as usize * WIDTH {
            self.resize(run, (run.lanes * 2).max(1));
        }
        let slot = run.bodies;
        run.bodies += 1;
        self.set(*run, slot, stand);
        self.set_changed(*run, slot, passes::tick());
        slot
    }

    /// Returns the body that fills the slot now.
    pub(super) fn take(&mut self, run: &mut Run, slot: u32) -> Option<Word> {
        let last = run.bodies - 1;
        let moved = (last != slot).then(|| self.get(*run, last));
        if let Some(stand) = moved {
            self.set(*run, slot, stand);
            self.set_changed(*run, slot, self.changed(*run, last));
        }
        self.lanes[run.first as usize + last as usize / WIDTH].clear(last as usize % WIDTH);
        run.bodies = last;
        if last == 0 {
            self.release(run);
        } else if last as usize * 4 <= run.lanes as usize * WIDTH && run.lanes > 1 {
            self.resize(run, run.lanes / 2);
        }
        moved.map(|stand| stand.word)
    }

    /// Moves the bodies to a piece of `lanes` lanes, a power of two. They keep their slots.
    fn resize(&mut self, run: &mut Run, lanes: u32) {
        let class = lanes.trailing_zeros() as usize;
        if self.free.len() <= class {
            self.free.resize_with(class + 1, Vec::new);
        }
        let first = self.free[class].pop().unwrap_or_else(|| {
            let first = self.lanes.len();
            self.lanes.resize(first + lanes as usize, EMPTY);
            first as u32
        });
        let old = run.first as usize..(run.first + run.lanes.min(lanes)) as usize;
        self.lanes.copy_within(old, first as usize);
        let bodies = run.bodies;
        self.release(run);
        *run = Run {
            first,
            lanes,
            bodies,
        };
    }

    fn release(&mut self, run: &mut Run) {
        if run.lanes != 0 {
            let old = run.first as usize..(run.first + run.lanes) as usize;
            self.lanes[old].fill(EMPTY);
            self.free[run.lanes.trailing_zeros() as usize].push(run.first);
        }
        *run = Run::default();
    }
}

impl Lane {
    /// One bit for each body that a step does not settle.
    fn unsettled(&self, edges: &Edges) -> u32 {
        let mut bits = 0;
        for at in 0..WIDTH {
            let reach = self.word[at].reach_yd();
            let near = (edges.near + self.radius[at] - reach).max(0.);
            let far = edges.far + self.radius[at] + reach;
            let away = |(x, y): (f32, f32)| {
                let (dx, dy) = (self.x[at] - x, self.y[at] - y);
                dx * dx + dy * dy
            };
            let (from, to) = (away(edges.from), away(edges.to));
            let inside = (from < near * near) & (to < near * near) & !self.word[at].is(Word::HIDES);
            let outside = (from > far * far) & (to > far * far);
            // A body whose place is no number is neither.
            let settled = (self.changed[at] <= edges.since) & (inside | outside);
            bits |= u32::from(!settled) << at;
        }
        bits
    }

    fn clear(&mut self, at: usize) {
        self.x[at] = NOWHERE;
        self.y[at] = NOWHERE;
        self.radius[at] = 0.;
        self.word[at] = Word(0);
        self.changed[at] = passes::TESTED;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stand(number: u32) -> Stand {
        Stand {
            x: number as f32,
            y: 0.,
            radius: 0.4,
            word: Word::new(number, 0., 0),
        }
    }

    fn numbers(lanes: &Lanes, run: Run) -> Vec<u32> {
        let words = lanes.of(run).iter().flat_map(|lane| lane.word);
        words.take(run.bodies as usize).map(Word::number).collect()
    }

    #[test]
    fn a_word_holds_the_largest_number_and_never_less_than_the_reach() {
        let word = Word::new(MOST_BODIES as u32 - 1, 10.1, Word::HIDES | Word::WALKS);
        assert_eq!(word.number(), MOST_BODIES as u32 - 1);
        assert_eq!(word.reach_yd(), 10.25);
        assert!(word.is(Word::HIDES) && word.is(Word::WALKS) && !word.is(Word::CHARACTER));
        assert_eq!(
            Word::new(1, LONGEST_REACH_YD, 0).reach_yd(),
            LONGEST_REACH_YD
        );
    }

    #[test]
    fn a_run_that_grows_and_empties_keeps_its_bodies_without_holes() {
        let mut lanes = Lanes::default();
        let (mut run, mut other) = (Run::default(), Run::default());
        for number in 0..40 {
            assert_eq!(lanes.push(&mut run, stand(number)), number);
            lanes.push(&mut other, stand(100 + number));
        }
        assert_eq!(numbers(&lanes, run), Vec::from_iter(0..40));
        assert_eq!(lanes.take(&mut run, 3), Some(Word::new(39, 0., 0)));
        assert_eq!(lanes.take(&mut run, 38), None);
        assert_eq!(numbers(&lanes, run)[3], 39);
        assert_eq!(numbers(&lanes, other), Vec::from_iter(100..140));
        while run.bodies != 0 {
            lanes.take(&mut run, 0);
        }
        let used = lanes.lanes.len();
        for number in 0..40 {
            lanes.push(&mut run, stand(number));
        }
        assert_eq!(
            lanes.lanes.len(),
            used,
            "an emptied run gives its lanes back"
        );
    }

    #[test]
    fn a_crowd_that_passes_leaves_no_lanes_behind() {
        let mut lanes = Lanes::default();
        let mut blocks = [Run::default(); 50];
        for run in &mut blocks {
            for number in 0..200 {
                lanes.push(run, stand(number));
            }
            while run.bodies > 1 {
                lanes.take(run, 0);
            }
        }
        // One lane for each block, and once the pieces that the crowd grew through.
        assert!(lanes.lanes.len() < 50 + 2 * 64);
        assert!(blocks.iter().all(|run| run.lanes == 1));
    }

    #[test]
    fn a_free_place_is_beyond_every_map() {
        let mut lanes = Lanes::default();
        let mut run = Run::default();
        lanes.push(&mut run, stand(1));
        lanes.push(&mut run, stand(2));
        lanes.take(&mut run, 0);
        assert_eq!(lanes.of(run)[0].x[1..], [NOWHERE; 7]);
    }

    fn unsettled(lanes: &Lanes, run: Run, (from, to): (f32, f32), since: u32) -> Vec<u32> {
        let edges = Edges {
            from: (from, 0.),
            to: (to, 0.),
            near: 100.,
            far: 101.,
            since,
        };
        let (mut open, mut found) = (Vec::new(), Vec::new());
        lanes.unsettled(&[run], &edges, &mut open);
        lanes.words(&open, |word| found.push(word.number()));
        found
    }

    fn lane_of(stands: &[Stand]) -> (Lanes, Run) {
        let (mut lanes, mut run) = (Lanes::default(), Run::default());
        for stand in stands {
            let slot = lanes.push(&mut run, *stand);
            lanes.set_changed(run, slot, passes::TESTED);
        }
        (lanes, run)
    }

    #[test]
    fn a_step_leaves_open_what_is_near_an_edge_of_sight_at_one_of_its_ends() {
        // One body each 10 yards, with a radius of 0.4.
        let stands: Vec<_> = (0..30)
            .map(|n| Stand {
                x: 10. * n as f32,
                ..stand(n)
            })
            .collect();
        let (lanes, run) = lane_of(&stands);
        assert_eq!(unsettled(&lanes, run, (0., 0.), 0), Vec::<u32>::new());
        assert_eq!(unsettled(&lanes, run, (0., 10.), 0), [11]);
        assert_eq!(unsettled(&lanes, run, (10., 0.), 0), [11]);
        assert_eq!(unsettled(&lanes, run, (-1., 0.), 0), [10]);
        assert_eq!(
            unsettled(&lanes, run, (100., 150.), 0),
            [0, 1, 2, 3, 4, 21, 22, 23, 24, 25]
        );
    }

    #[test]
    fn a_step_leaves_open_what_walks_across_an_edge_hides_or_has_no_place() {
        let at = |number, x, reach, kinds| Stand {
            x,
            word: Word::new(number, reach, kinds),
            ..stand(number)
        };
        let (lanes, run) = lane_of(&[
            at(0, 90., 5., 0),
            at(1, 90., 15., 0),
            at(2, 110., 5., 0),
            at(3, 110., 15., 0),
            at(4, 10., 0., Word::HIDES),
            at(5, 150., 0., Word::HIDES),
            at(6, f32::NAN, 0., 0),
        ]);
        assert_eq!(unsettled(&lanes, run, (0., 1.), 0), [1, 3, 4, 6]);
    }

    #[test]
    fn a_step_leaves_open_what_changed_after_the_last_pass() {
        let (mut lanes, run) = lane_of(&[stand(0), stand(1)]);
        lanes.set_changed(run, 1, 7);
        assert_eq!(unsettled(&lanes, run, (0., 1.), 7), Vec::<u32>::new());
        assert_eq!(unsettled(&lanes, run, (0., 1.), 6), [1]);
    }
}
