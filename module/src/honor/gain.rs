//! vmangos `MaNGOS::Honor::GetHonorGain` and `HonorMgr::DishonorableKillPoints` at patch 1.12.

/// vmangos `RACIAL_LEADER_HONOR` from patch 1.7 on.
pub(crate) const RACIAL_LEADER_HONOR: u32 = 488;

// From patch 1.12 each kill of one victim on one day is worth a tenth less; the tenth is worth 0.
const DAILY_KILLS_OF_ONE_VICTIM: u32 = 10;

/// One kill's honor before its shares; `kills_today` counts earlier kills of this victim today.
pub(crate) fn honorable_kill_points(
    killer_level: u32,
    victim_level: u32,
    victim_visual_rank: u8,
    kills_today: u32,
) -> f32 {
    if kills_today >= DAILY_KILLS_OF_ONE_VICTIM {
        return 0.0;
    }
    let level_factor = crate::xp::base_gain_level_factor(killer_level, victim_level);
    let repeat_factor = 1.0 - kills_today as f32 / DAILY_KILLS_OF_ONE_VICTIM as f32;
    let level_coefficient = match killer_level {
        60.. => 1.0,
        50..=59 => 0.9545,
        40..=49 => 0.5707,
        30..=39 => 0.3434,
        20..=29 => 0.2070,
        _ => 0.1212,
    };
    let rank_factor = f64::from(188.3_f32) * (0.05331 * f64::from(victim_visual_rank)).exp();
    (level_coefficient * f64::from(repeat_factor) * rank_factor * f64::from(level_factor)) as f32
}

/// vmangos `RewardHonorOnDeath` for a killer outside a Group, in its order of operations.
pub(crate) fn lone_share(points: f32, dealt: u32, total: u64) -> u32 {
    (points * dealt as f32 / total as f32) as u32
}

/// vmangos `RewardHonorOnDeath` for each of a Group's `members` in reward range.
pub(crate) fn group_share(points: f32, dealt: u64, total: u64, members: u32) -> u32 {
    let share = dealt as f32 * crate::xp::group_xp_rate(members) / total as f32 / members as f32;
    (points * share) as u32
}

/// The rank points a Dishonorable Kill costs a killer of `level`.
pub(crate) fn dishonorable_kill_points(level: u32) -> f32 {
    let above = |floor: u32| (level - floor) as f32;
    let points = match level {
        30..=35 => 10.0 + 1.5 * above(29),
        36..=41 => 10.0 + 9.0 + 2.0 * above(35),
        42..=50 => 10.0 + 21.0 + 3.2 * above(41),
        51.. => 10.0 + 50.0 + 4.0 * above(50),
        _ => 10.0,
    };
    points.min(100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Formulas.h:181-224 and Player.cpp:21847 at patch 1.12. Compare the integer
    // points actually awarded, including the last paying kill and first non-grey level.
    #[test]
    fn level_brackets_and_party_size_bound_the_honor_award() {
        for (level, even, ranked, last, first) in [
            (19, 22, 57, 4, 21),
            (20, 38, 98, 8, 37),
            (29, 38, 98, 8, 37),
            (30, 64, 163, 13, 56),
            (39, 64, 163, 13, 56),
            (40, 107, 272, 22, 87),
            (49, 107, 272, 22, 80),
            (50, 179, 454, 37, 126),
            (59, 179, 454, 37, 118),
            (60, 188, 476, 39, 116),
        ] {
            let award = |victim, rank, prior| {
                lone_share(honorable_kill_points(level, victim, rank, prior), 100, 100)
            };
            let grey = crate::xp::grey_level(level);
            assert_eq!(award(level, 0, 0), even);
            assert_eq!(award(level + 4, 14, 0), ranked);
            assert_eq!(award(level + 5, 14, 0), ranked);
            assert_eq!(award(level, 14, 9), last);
            assert_eq!(award(level, 14, 10), 0);
            assert_eq!(award(grey, 14, 0), 0);
            assert_eq!(award(grey + 1, 14, 0), first);
        }
        for (members, expected) in [
            (1, 188),
            (2, 94),
            (3, 73),
            (4, 61),
            (5, 52),
            (6, 21),
            (10, 9),
            (19, 0),
            (20, 0),
            (21, 0),
            (40, 0),
        ] {
            assert_eq!(group_share(188.3, 100, 100, members), expected);
        }
    }

    #[test]
    fn an_even_kill_at_sixty_is_worth_the_base_honor() {
        assert_eq!(honorable_kill_points(60, 60, 0, 0) as u32, 188);
    }

    #[test]
    fn a_ranked_victim_is_worth_more() {
        // 188.3 * e^(0.05331 * 14) = 397.2.
        assert_eq!(honorable_kill_points(60, 60, 14, 0) as u32, 397);
        // 188.3 * e^(0.05331 * 3) = 220.96.
        assert_eq!(honorable_kill_points(60, 60, 3, 0) as u32, 220);
    }

    #[test]
    fn each_repeated_kill_of_a_victim_is_worth_a_tenth_less_and_the_tenth_nothing() {
        assert_eq!(honorable_kill_points(60, 60, 0, 1) as u32, 169);
        assert_eq!(honorable_kill_points(60, 60, 0, 5) as u32, 94);
        assert_eq!(honorable_kill_points(60, 60, 0, 9) as u32, 18);
        assert_eq!(honorable_kill_points(60, 60, 0, 10), 0.0);
    }

    #[test]
    fn the_level_difference_scales_honor_and_a_grey_victim_is_worth_none() {
        // A level 60 killer: zero difference 17, so a level 55 victim is worth 12/17.
        assert_eq!(honorable_kill_points(60, 55, 0, 0) as u32, 132);
        // Grey to a level 60 killer at level 47 and below.
        assert_eq!(honorable_kill_points(60, 47, 0, 0), 0.0);
        // Four levels above caps the bonus at 20 percent; the level 20 coefficient is 0.2070.
        assert_eq!(honorable_kill_points(20, 30, 0, 0) as u32, 46);
    }

    #[test]
    fn a_lone_killer_earns_its_part_of_the_damage() {
        // 188.3 for the kill: all of it, 40 percent of it, and none for a trace of the damage.
        assert_eq!(lone_share(188.3, 500, 500), 188);
        assert_eq!(lone_share(188.3, 40, 100), 75);
        assert_eq!(lone_share(188.3, 1, 1000), 0);
    }

    #[test]
    fn a_group_splits_its_part_evenly_with_the_size_bonus() {
        // Two members: no bonus, half each.
        assert_eq!(group_share(188.3, 100, 100, 2), 94);
        // Three members share 1.166 times the kill: 73.2 each.
        assert_eq!(group_share(188.3, 100, 100, 3), 73);
        // Five members share 1.4 times the kill: 52.7 each.
        assert_eq!(group_share(188.3, 100, 100, 5), 52);
        // A Group that dealt half the damage splits half the kill: 47.1 each of two.
        assert_eq!(group_share(188.3, 50, 100, 2), 47);
        // A raid of ten shares half the kill: 9.4 each.
        assert_eq!(group_share(188.3, 100, 100, 10), 9);
    }

    #[test]
    fn a_dishonorable_kill_costs_more_with_level_up_to_a_hundred() {
        // HonorMgr.cpp:1035, including the fractional segment and the cap.
        for (level, cost) in [
            (1, 10.0),
            (29, 10.0),
            (30, 11.5),
            (35, 19.0),
            (36, 21.0),
            (41, 31.0),
            (42, 34.2),
            (46, 47.0),
            (50, 59.8),
            (51, 64.0),
            (59, 96.0),
            (60, 100.0),
            (61, 100.0),
        ] {
            assert!((dishonorable_kill_points(level) - cost).abs() < 0.00001);
        }
    }
}
