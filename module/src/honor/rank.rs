//! vmangos `HonorMgr::CalculateRank` and `CalculateRankInfo`, for the ranks rank points reach.

/// The rank byte is 0 or 5 to 18; rank points never fall below 0, so ranks 1 to 4 stay unused.
pub(crate) const FIRST_RANK: u8 = 5;
pub(crate) const TOP_RANK: u8 = 18;

const FIRST_RANK_POINTS: f32 = 2000.0;
const POINTS_PER_RANK: f32 = 5000.0;

pub(crate) fn rank_of(rank_points: f32) -> u8 {
    if rank_points.is_nan() || rank_points <= 0.0 {
        0
    } else if rank_points < FIRST_RANK_POINTS {
        FIRST_RANK
    } else if rank_points > f32::from(TOP_RANK - FIRST_RANK - 1) * POINTS_PER_RANK {
        TOP_RANK
    } else {
        (rank_points / POINTS_PER_RANK) as u8 + FIRST_RANK + 1
    }
}

/// The rank number the client shows, 1 to 14; 0 for no rank.
pub(crate) fn visual_rank(rank: u8) -> u8 {
    rank.saturating_sub(FIRST_RANK - 1)
}

/// The rank a Character keeps for its gear: the higher of `highest` and `rank`.
pub(crate) fn highest(highest: u8, rank: u8) -> u8 {
    if visual_rank(rank) > visual_rank(highest) {
        rank
    } else {
        highest
    }
}

fn point_bounds(rank: u8) -> (f32, f32) {
    if rank <= FIRST_RANK {
        return (0.0, FIRST_RANK_POINTS);
    }
    let max = f32::from(rank - FIRST_RANK) * POINTS_PER_RANK;
    let min = if max > POINTS_PER_RANK {
        max - POINTS_PER_RANK
    } else {
        FIRST_RANK_POINTS
    };
    (min, max)
}

/// PLAYER_FIELD_BYTES2 byte 0: how far `rank_points` reach into their rank, 0 to 255.
pub(crate) fn progress_bar(rank_points: f32) -> u8 {
    let (min, max) = point_bounds(rank_of(rank_points));
    ((rank_points.trunc() - min) / (max - min) * 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_points_map_to_the_vmangos_ranks() {
        assert_eq!(rank_of(0.0), 0);
        assert_eq!(rank_of(0.1), 5);
        assert_eq!(rank_of(1999.9), 5);
        assert_eq!(rank_of(2000.0), 6);
        assert_eq!(rank_of(4999.9), 6);
        assert_eq!(rank_of(5000.0), 7);
        assert_eq!(rank_of(55_000.0), 17);
        assert_eq!(rank_of(60_000.0), 18);
        assert_eq!(rank_of(65_000.0), 18);
    }

    #[test]
    fn the_visual_rank_counts_from_one_at_the_first_rank() {
        assert_eq!(visual_rank(0), 0);
        assert_eq!(visual_rank(5), 1);
        assert_eq!(visual_rank(7), 3);
        assert_eq!(visual_rank(18), 14);
    }

    #[test]
    fn the_highest_rank_never_falls() {
        assert_eq!(highest(0, 6), 6);
        assert_eq!(highest(9, 6), 9);
        assert_eq!(highest(9, 0), 9);
    }

    #[test]
    fn the_progress_bar_spans_each_rank() {
        assert_eq!(progress_bar(0.0), 0);
        assert_eq!(progress_bar(1000.0), 127);
        assert_eq!(progress_bar(2000.0), 0);
        assert_eq!(progress_bar(3500.0), 127);
        assert_eq!(progress_bar(5000.0), 0);
        assert_eq!(progress_bar(7500.0), 127);
        assert_eq!(progress_bar(62_500.0), 127);
        assert_eq!(progress_bar(65_000.0), 255);
    }
}
