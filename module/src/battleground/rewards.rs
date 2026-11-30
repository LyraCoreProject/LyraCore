//! Bonus honor, as vmangos `BattleGround::RewardHonorToTeam`; a kill earns honor in `crate::honor`.

use spacetimedb::ReducerContext;

use super::tables::Battleground;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reward {
    MatchEnded {
        won: bool,
    },
    /// The Character's side captured a flag.
    FlagCaptured,
}

/// vmangos `UpdatePlayerScore(SCORE_BONUS_HONOR)`: the scoreboard counts only honor that was added.
pub(crate) fn grant(
    ctx: &ReducerContext,
    battleground: &Battleground,
    character_guid: u64,
    reward: Reward,
) {
    let honor = super::rules::of(battleground.kind)
        .map_or(0, |rules| rules.bonus_honor(reward, battleground.bracket));
    if crate::honor::award_bonus(ctx, character_guid, honor) {
        super::battle::score(ctx, character_guid, |row| row.bonus_honor += honor);
    }
}
