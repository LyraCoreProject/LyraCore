//! vmangos `HonorMaintenancer`: a week's standings per team and the rank points they earn.

use std::collections::BTreeMap;

use super::HonorConfig;

// The 1.12 share of a team's pool that stands at or above each bracket; bracket 14 comes last.
const BRACKET_SHARES: [f32; 14] = [
    1.000, 0.845, 0.697, 0.566, 0.436, 0.327, 0.228, 0.159, 0.100, 0.060, 0.035, 0.020, 0.008,
    0.003,
];

/// Whether a weekly pass ranks: a Shard of a split Realm holds part of each team and withholds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standings {
    Ranked,
    Withheld,
}

/// One Character's week, as the weekly pass reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Contender {
    pub(crate) character_guid: u64,
    pub(crate) team: u32,
    pub(crate) level: u32,
    pub(crate) honorable_kills: u32,
    pub(crate) honor: u32,
    pub(crate) rank_points: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Outcome {
    /// The place in the team's standings, from 1; 0 for a Character below the kill minimum.
    pub(crate) standing: u32,
    pub(crate) rank_points: f32,
}

/// vmangos `HonorMaintenancer::GenerateScores`: the honor and rank points at each bracket edge.
struct Brackets {
    places: [f32; 14],
    honor: [f32; 15],
    rank_points: [f32; 15],
}

impl Brackets {
    /// `pool` holds the honor of a team's standings, highest first.
    fn of(pool: &[f32], pool_size: u32) -> Option<Self> {
        let top = *pool.first()?;
        // A place is counted from 1; place 0 and a place past the pool hold no honor.
        let honor_at = |place: f32| {
            (place as usize)
                .checked_sub(1)
                .and_then(|index| pool.get(index))
                .copied()
                .unwrap_or(0.0)
        };
        let size = if pool_size == 0 {
            pool.len() as f32
        } else {
            pool_size as f32
        };
        let places = BRACKET_SHARES.map(|share| (share * size + 0.5).floor());
        let mut rank_points = [0.0; 15];
        rank_points[1] = 400.0;
        for (bracket, points) in rank_points.iter_mut().enumerate().take(14).skip(2) {
            *points = (bracket - 1) as f32 * 1000.0;
        }
        rank_points[14] = 13_000.0;
        let mut honor = [0.0; 15];
        let mut top_placed = false;
        for bracket in 1..=13 {
            let at_edge = honor_at(places[bracket]);
            let sum = if at_edge == 0.0 {
                0.0
            } else {
                at_edge + honor_at(places[bracket] + 1.0)
            };
            honor[bracket] = sum / 2.0;
            if !top_placed && sum == 0.0 {
                honor[bracket] = if honor[bracket - 1] == 0.0 { 0.0 } else { top };
                top_placed = true;
            }
        }
        honor[14] = if top_placed { 0.0 } else { top };
        Some(Self {
            places,
            honor,
            rank_points,
        })
    }

    /// vmangos `HonorMaintenancer::CalculateRpEarning`.
    fn earned(&self, honor: f32) -> f32 {
        let mut bracket = 0;
        while bracket < 14 && self.places[bracket] > 0.0 && self.honor[bracket] <= honor {
            bracket += 1;
        }
        let Some(below) = bracket.checked_sub(1) else {
            return self.rank_points[bracket];
        };
        if self.honor[bracket] > honor && honor >= self.honor[below] {
            return (self.rank_points[bracket] - self.rank_points[below])
                * (honor - self.honor[below])
                / (self.honor[bracket] - self.honor[below])
                + self.rank_points[below];
        }
        self.rank_points[bracket]
    }
}

/// vmangos `CalculateRpDecay`: a net loss is halved and capped at 2500 a week.
pub(crate) fn decayed(earned: f32, rank_points: f32, rate: f32) -> f32 {
    let decay = (rate * rank_points + 0.5).floor();
    let mut change = earned - decay;
    if change < 0.0 {
        change /= 2.0;
    }
    rank_points + change.max(-2500.0)
}

/// vmangos `HonorMaintenancer::MaximumRpAtLevel`.
pub(crate) fn max_rank_points(level: u32) -> f32 {
    let points = match level {
        0..=29 => 6500,
        30..=35 => 7150 + 975 * (level - 30),
        36..=39 => 12_025 + 1300 * (level - 35),
        40..=43 => 17_225 + 1625 * (level - 39),
        44..=52 => 23_725 + 2275 * (level - 43),
        53..=60 => 44_200 + 2600 * (level - 52),
        _ => 65_000,
    };
    points as f32
}

/// Rank points as vmangos `FlushRankPoints` stores them: to a tenth, and 0 when not finite.
pub(crate) fn stored(rank_points: f32) -> f32 {
    if rank_points.is_finite() {
        ((f64::from(rank_points) * 10.0).round_ties_even() / 10.0) as f32
    } else {
        0.0
    }
}

/// A week without the kill minimum: no standing, and the rank points only decay.
pub(crate) fn idle(rank_points: f32, rate: f32) -> Outcome {
    Outcome {
        standing: 0,
        rank_points: stored(decayed(0.0, rank_points, rate)),
    }
}

/// vmangos `DoMaintenance` for one week. A withheld pass ranks nobody.
pub(crate) fn settle(
    contenders: &[Contender],
    standings: Standings,
    config: &HonorConfig,
) -> BTreeMap<u64, Outcome> {
    if standings == Standings::Withheld {
        return contenders
            .iter()
            .map(|contender| {
                let unranked = Outcome {
                    standing: 0,
                    rank_points: contender.rank_points,
                };
                (contender.character_guid, unranked)
            })
            .collect();
    }
    let mut outcomes = BTreeMap::new();
    let mut teams: BTreeMap<u32, Vec<&Contender>> = BTreeMap::new();
    for contender in contenders {
        if contender.honorable_kills < u32::from(config.minimum_kills) {
            outcomes.insert(
                contender.character_guid,
                idle(contender.rank_points, config.decay),
            );
        } else {
            teams.entry(contender.team).or_default().push(contender);
        }
    }
    for standings in teams.values_mut() {
        // HonorStanding compares only float contribution points. vmangos leaves ties
        // unspecified. Keep input order and give each tied Character its own place.
        standings.sort_by(|a, b| (b.honor as f32).total_cmp(&(a.honor as f32)));
        let pool: Vec<f32> = standings.iter().map(|c| c.honor as f32).collect();
        let Some(brackets) = Brackets::of(&pool, config.pool_size_per_faction) else {
            continue;
        };
        for (place, contender) in (1..).zip(standings.iter()) {
            let earned = brackets.earned(contender.honor as f32);
            let rank_points = decayed(earned, contender.rank_points, config.decay)
                .min(max_rank_points(contender.level));
            outcomes.insert(
                contender.character_guid,
                Outcome {
                    standing: place,
                    rank_points: stored(rank_points),
                },
            );
        }
    }
    outcomes
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLIANCE: u32 = 469;
    const HORDE: u32 = 67;

    fn ranked(contenders: &[Contender]) -> BTreeMap<u64, Outcome> {
        settle(contenders, Standings::Ranked, &HonorConfig::default())
    }

    fn contender(character_guid: u64, team: u32, honorable_kills: u32, honor: u32) -> Contender {
        Contender {
            character_guid,
            team,
            level: 60,
            honorable_kills,
            honor,
            rank_points: 0.0,
        }
    }

    #[test]
    fn a_lone_contender_takes_the_fourth_bracket() {
        // A pool of one fills brackets 1 to 3 and tops out in bracket 4, worth 3000 rank points.
        let outcomes = ranked(&[contender(1, ALLIANCE, 15, 900)]);
        assert_eq!(
            outcomes[&1],
            Outcome {
                standing: 1,
                rank_points: 3000.0
            }
        );
    }

    #[test]
    fn a_pool_of_two_ranks_by_honor_and_interpolates_inside_a_bracket() {
        // Edges: 200 at bracket 1, 700 at 2 to 5, the top at 6 (5000); 400 is 200 of 500 into 2.
        let outcomes = ranked(&[
            contender(1, ALLIANCE, 20, 400),
            contender(2, ALLIANCE, 20, 1000),
        ]);
        assert_eq!(
            outcomes[&2],
            Outcome {
                standing: 1,
                rank_points: 5000.0
            }
        );
        assert_eq!(
            outcomes[&1],
            Outcome {
                standing: 2,
                rank_points: 640.0
            }
        );
    }

    #[test]
    fn each_team_has_its_own_standings() {
        let outcomes = ranked(&[
            contender(1, ALLIANCE, 15, 900),
            contender(2, HORDE, 15, 100),
        ]);
        assert_eq!(outcomes[&1].standing, 1);
        assert_eq!(outcomes[&2].standing, 1);
    }

    #[test]
    fn fewer_than_fifteen_kills_earn_no_standing_and_only_decay() {
        let idle_week = Contender {
            rank_points: 10_000.0,
            ..contender(1, ALLIANCE, 14, 5000)
        };
        let outcomes = ranked(&[idle_week, contender(2, ALLIANCE, 15, 100)]);
        assert_eq!(
            outcomes[&1],
            Outcome {
                standing: 0,
                rank_points: 9000.0
            }
        );
        assert_eq!(outcomes[&2].standing, 1);
    }

    #[test]
    fn a_withheld_pass_gives_no_standing_and_changes_no_rank_points() {
        let ranked_before = Contender {
            rank_points: 10_000.0,
            ..contender(1, ALLIANCE, 20, 1000)
        };
        let idle_week = Contender {
            rank_points: 4000.0,
            ..contender(2, ALLIANCE, 0, 0)
        };
        let outcomes = settle(
            &[ranked_before, idle_week, contender(3, HORDE, 15, 900)],
            Standings::Withheld,
            &HonorConfig::default(),
        );
        let unranked = |rank_points| Outcome {
            standing: 0,
            rank_points,
        };
        assert_eq!(outcomes[&1], unranked(10_000.0));
        assert_eq!(outcomes[&2], unranked(4000.0));
        assert_eq!(outcomes[&3], unranked(0.0));
    }

    #[test]
    fn equal_honor_earns_equal_points_in_consecutive_places() {
        for (first, second) in [(9, 3), (3, 9)] {
            let outcomes = ranked(&[
                contender(first, ALLIANCE, 15, 500),
                contender(1, ALLIANCE, 20, 900),
                contender(second, ALLIANCE, 30, 500),
                contender(2, ALLIANCE, 15, 100),
            ]);
            assert_eq!(outcomes[&1].standing, 1);
            assert_eq!(outcomes[&first].standing, 2);
            assert_eq!(outcomes[&second].standing, 3);
            assert_eq!(outcomes[&2].standing, 4);
            assert_eq!(outcomes[&first].rank_points, outcomes[&second].rank_points);
        }
    }

    #[test]
    fn standings_compare_honor_at_the_precision_of_weekly_scores() {
        // WeeklyScore::cp stores both totals as 2^24.
        let outcomes = ranked(&[
            contender(9, ALLIANCE, 15, 16_777_216),
            contender(3, ALLIANCE, 15, 16_777_217),
        ]);
        assert_eq!(outcomes[&9].standing, 1);
        assert_eq!(outcomes[&3].standing, 2);
    }

    #[test]
    fn decay_takes_a_fifth_halves_a_net_loss_and_stops_at_2500() {
        assert_eq!(decayed(5000.0, 0.0, 0.2), 5000.0);
        assert_eq!(decayed(0.0, 10_000.0, 0.2), 9000.0);
        assert_eq!(decayed(13_000.0, 60_000.0, 0.2), 61_000.0);
        assert_eq!(decayed(0.0, 60_000.0, 0.2), 57_500.0);
    }

    #[test]
    fn the_level_caps_rank_points() {
        assert_eq!(max_rank_points(29), 6500.0);
        assert_eq!(max_rank_points(30), 7150.0);
        assert_eq!(max_rank_points(35), 12_025.0);
        assert_eq!(max_rank_points(39), 17_225.0);
        assert_eq!(max_rank_points(43), 23_725.0);
        assert_eq!(max_rank_points(52), 44_200.0);
        assert_eq!(max_rank_points(60), 65_000.0);
        let low_level = Contender {
            level: 20,
            rank_points: 6000.0,
            ..contender(1, ALLIANCE, 15, 900)
        };
        // 6000 + 3000 earned - 1200 decay = 7800, above the 6500 a level 20 Character may hold.
        assert_eq!(ranked(&[low_level])[&1].rank_points, 6500.0);
    }

    #[test]
    fn stored_rank_points_keep_one_decimal() {
        assert_eq!(stored(1234.56), 1234.6);
        // FlushRankPoints uses printf %.1f, rounding exact halfway cases to even.
        assert_eq!(stored(1234.25), 1234.2);
        assert_eq!(stored(1234.75), 1234.8);
        assert_eq!(stored(f32::NAN), 0.0);
        assert_eq!(stored(f32::INFINITY), 0.0);
    }
}
