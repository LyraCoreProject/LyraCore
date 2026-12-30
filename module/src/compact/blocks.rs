//! The blocks of all maps. Blocks that stand side by side on a map lie side by side in memory, so that
//! a scan finds all of them in a few lines.

use std::ops::RangeInclusive;

use rustc_hash::FxHashMap;

use super::lanes::Run;

/// Blocks along each side of a map.
pub(super) const PER_SIDE: u32 = 342;
/// Blocks along each side of a page.
const SIDE: u32 = 16;
const PAGES_PER_SIDE: u32 = PER_SIDE.div_ceil(SIDE);
const BLOCKS: u32 = SIDE * SIDE;

/// The block of the bodies that reach too far from their place in the lane.
pub(super) const WIDE: u32 = u32::MAX - 1;
/// The block of the units with a sight range of their own.
pub(super) const FAR: u32 = u32::MAX;

#[derive(Clone, Copy, Default)]
pub(super) struct Block {
    pub(super) units: Run,
    pub(super) objects: Run,
}

impl Block {
    pub(super) fn run(&self, objects: bool) -> Run {
        if objects {
            self.objects
        } else {
            self.units
        }
    }

    pub(super) fn run_mut(&mut self, objects: bool) -> &mut Run {
        if objects {
            &mut self.objects
        } else {
            &mut self.units
        }
    }
}

struct Page {
    place: u32,
    /// Which page of its map, or [`WIDE`] for the two blocks that stand nowhere.
    at: u32,
    bodies: u32,
    blocks: [Block; BLOCKS as usize],
}

#[derive(Default)]
pub(super) struct Blocks {
    pages: Vec<Page>,
    free: Vec<u32>,
    page_at: FxHashMap<(u32, u32), u32>,
}

impl Blocks {
    /// `None` for [`super::body::NONE`].
    pub(super) fn get(&self, number: u32) -> Option<&Block> {
        let page = self.pages.get((number / BLOCKS) as usize)?;
        Some(&page.blocks[(number % BLOCKS) as usize])
    }

    /// The place that holds a block, and where it stands there.
    pub(super) fn at(&self, number: u32) -> Option<(u32, u32)> {
        let page = self.pages.get((number / BLOCKS) as usize)?;
        let slot = number % BLOCKS;
        let at = if page.at == WIDE {
            WIDE + slot
        } else {
            let x = page.at / PAGES_PER_SIDE * SIDE + slot / SIDE;
            let y = page.at % PAGES_PER_SIDE * SIDE + slot % SIDE;
            x * PER_SIDE + y
        };
        Some((page.place, at))
    }

    /// The number of a block that one more body enters.
    pub(super) fn enter(&mut self, place: u32, at: u32) -> u32 {
        let (page_at, slot) = page_of(at);
        let page = *self.page_at.entry((place, page_at)).or_insert_with(|| {
            let page = Page {
                place,
                at: page_at,
                bodies: 0,
                blocks: [Block::default(); BLOCKS as usize],
            };
            match self.free.pop() {
                Some(free) => {
                    self.pages[free as usize] = page;
                    free
                }
                None => {
                    self.pages.push(page);
                    self.pages.len() as u32 - 1
                }
            }
        });
        self.pages[page as usize].bodies += 1;
        page * BLOCKS + slot
    }

    /// The run that a body enters or leaves.
    pub(super) fn run_mut(&mut self, number: u32, objects: bool) -> &mut Run {
        let page = &mut self.pages[(number / BLOCKS) as usize];
        page.blocks[(number % BLOCKS) as usize].run_mut(objects)
    }

    /// After the lanes of the block gave the body up.
    pub(super) fn leave(&mut self, number: u32) {
        let page = &mut self.pages[(number / BLOCKS) as usize];
        page.bodies -= 1;
        if page.bodies == 0 {
            self.page_at.remove(&(page.place, page.at));
            self.free.push(number / BLOCKS);
        }
    }

    /// The blocks of a rectangle, column by column.
    pub(super) fn each_in(
        &self,
        place: u32,
        [xs, ys]: &[RangeInclusive<u32>; 2],
        mut visit: impl FnMut(&[Block]),
    ) {
        let clip = |side: &RangeInclusive<u32>, page: u32| {
            let first = (*side.start()).max(page * SIDE) % SIDE;
            let last = (*side.end()).min(page * SIDE + SIDE - 1) % SIDE;
            first as usize..=last as usize
        };
        for x in xs.start() / SIDE..=xs.end() / SIDE {
            for y in ys.start() / SIDE..=ys.end() / SIDE {
                let Some(page) = self.page_at.get(&(place, x * PAGES_PER_SIDE + y)) else {
                    continue;
                };
                let (columns, _) = self.pages[*page as usize]
                    .blocks
                    .as_chunks::<{ SIDE as usize }>();
                for column in &columns[clip(xs, x)] {
                    visit(&column[clip(ys, y)]);
                }
            }
        }
    }

    /// [`WIDE`] and [`FAR`] of a place.
    pub(super) fn anywhere(&self, place: u32) -> &[Block] {
        let page = self.page_at.get(&(place, WIDE));
        page.map_or(&[], |page| &self.pages[*page as usize].blocks[..2])
    }

    #[cfg(any(test, feature = "conformance_test_fixture"))]
    pub(super) fn is_empty(&self) -> bool {
        self.page_at.is_empty()
    }

    #[cfg(feature = "conformance_test_fixture")]
    pub(super) fn assert_whole(&self, bodies: usize) {
        let pages = self.page_at.iter().map(|(key, page)| {
            let page = &self.pages[*page as usize];
            assert_eq!((page.place, page.at), *key);
            assert_ne!(page.bodies, 0, "COMPACT AUDIT: an empty page {key:?}");
            let runs = page.blocks.iter().flat_map(|b| [b.units, b.objects]);
            let inside: u32 = runs.map(|run| run.bodies).sum();
            assert_eq!(page.bodies, inside, "COMPACT AUDIT: page {key:?}");
            inside as usize
        });
        assert_eq!(
            pages.sum::<usize>(),
            bodies,
            "COMPACT AUDIT: bodies in lanes"
        );
    }
}

/// The page of a block, and the place of the block in it.
fn page_of(at: u32) -> (u32, u32) {
    if at >= WIDE {
        return (WIDE, at - WIDE);
    }
    let (x, y) = (at / PER_SIDE, at % PER_SIDE);
    (
        x / SIDE * PAGES_PER_SIDE + y / SIDE,
        x % SIDE * SIDE + y % SIDE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_knows_where_it_stands() {
        let mut blocks = Blocks::default();
        let last = PER_SIDE * PER_SIDE - 1;
        for at in [0, 15, 16, PER_SIDE, 17 * PER_SIDE + 40, last, WIDE, FAR] {
            let number = blocks.enter(3, at);
            assert_eq!(blocks.at(number), Some((3, at)));
            blocks.leave(number);
        }
        assert!(blocks.is_empty());
        assert_eq!(blocks.pages.len(), 1, "a page is used again");
    }

    #[test]
    fn a_rectangle_over_four_pages_gives_each_of_its_blocks_once() {
        let mut blocks = Blocks::default();
        for x in 12..20 {
            for y in 12..20 {
                let number = blocks.enter(0, x * PER_SIDE + y);
                blocks.run_mut(number, false).bodies = x * 100 + y;
            }
        }
        blocks.enter(1, 15 * PER_SIDE + 15);
        let mut found = Vec::new();
        blocks.each_in(0, &[14..=17, 15..=16], |column| {
            found.extend(column.iter().map(|block| block.units.bodies));
        });
        let wanted = [1415, 1515, 1416, 1516, 1615, 1715, 1616, 1716];
        found.sort_unstable();
        let mut wanted = wanted.to_vec();
        wanted.sort_unstable();
        assert_eq!(found, wanted);
        assert!(blocks.anywhere(0).is_empty());
    }
}
