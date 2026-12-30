//! Blocks of four by four grid cells. What a scan of the cells around a point reads is held per
//! block, so that it lies in a few places in memory.

use super::*;

/// The map, the Instance and the id of the block.
pub(super) type BlockKey = (u32, u64, i64);

/// The block of a cell, and the number of the cell there.
pub(super) fn block_of(map: u32, instance: u64, cell: i64) -> (BlockKey, u8) {
    let (x, y) = grid_cell_of_id(cell);
    let block = (map, instance, grid_cell_id(x >> 2, y >> 2));
    (block, ((x & 3) << 2 | (y & 3)) as u8)
}

/// The cells of a block, one range for each of its columns.
pub(super) fn columns_of(block: i64) -> impl Iterator<Item = RangeInclusive<i64>> {
    let (x, y) = grid_cell_of_id(block);
    (x * 4..x * 4 + 4).map(move |x| grid_cell_id(x, y * 4)..=grid_cell_id(x, y * 4 + 3))
}

/// Some cells of a block, one bit for each.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Cells(u16);

impl Cells {
    #[cfg(test)]
    pub(super) const ALL: Self = Self(u16::MAX);

    pub(super) fn one(number: u8) -> Self {
        Self(1 << number)
    }

    pub(super) fn hold(self, number: u8) -> bool {
        self.0 & 1 << number != 0
    }

    pub(super) fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(super) fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// One range for each column, from the first of these cells to the last one.
    pub(super) fn ranges(self, block: i64) -> impl Iterator<Item = RangeInclusive<i64>> {
        columns_of(block).enumerate().filter_map(move |(x, cells)| {
            let rows = self.0 >> (4 * x) & 0xF;
            let first = cells.start() + i64::from(rows.trailing_zeros());
            (rows != 0).then(|| first..=cells.start() + i64::from(rows.ilog2()))
        })
    }
}

/// The blocks that these cells lie in.
pub(super) fn covering(
    ranges: impl Iterator<Item = (u32, u64, RangeInclusive<i64>)>,
) -> Vec<(BlockKey, Cells)> {
    let mut blocks: Vec<(BlockKey, Cells)> = Vec::new();
    for (map, instance, cells) in ranges {
        let mut last = usize::MAX;
        for (key, number) in cells.map(|cell| block_of(map, instance, cell)) {
            if blocks.get(last).is_none_or(|block| block.0 != key) {
                let known = blocks.iter().position(|block| block.0 == key);
                last = known.unwrap_or(blocks.len());
                if known.is_none() {
                    blocks.push((key, Cells(0)));
                }
            }
            blocks[last].1 .0 |= 1 << number;
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_hold_exactly_the_cells_of_a_scan() {
        for (x, y) in [(0., 0.), (-8949.9, -132.4), (16_999., 40.)] {
            let ranges = || {
                covering_cell_disc(x, y, 150.)
                    .flat_map(|(x, low, high)| column_ranges(x, low, high))
                    .map(|cells| (1, 2, cells))
            };
            let mut wanted: Vec<i64> = ranges().flat_map(|(_, _, cells)| cells).collect();
            let mut found = Vec::new();
            for (key, covered) in covering(ranges()) {
                let cells: Vec<i64> = columns_of(key.2).flatten().collect();
                assert_eq!(cells.len(), 16);
                for cell in cells {
                    let (block, number) = block_of(1, 2, cell);
                    assert_eq!(block, key);
                    if covered.hold(number) {
                        found.push(cell);
                    }
                }
            }
            wanted.sort_unstable();
            found.sort_unstable();
            assert_eq!(found, wanted);
        }
    }
}
