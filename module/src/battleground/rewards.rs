//! The one place battleground honor and Marks of Honor will be granted; `grant` gives nothing yet.

use spacetimedb::ReducerContext;

use super::tables::Battleground;

#[allow(dead_code, reason = "the honor system will read what was earned")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reward {
    /// The battleground ended; vmangos casts the template's win or lose spell and gives honor.
    MatchEnded { won: bool },
    /// The Character killed `victim_guid`; vmangos counts an honorable kill.
    HonorableKill { victim_guid: u64 },
    /// The Character's side captured a flag; vmangos gives bonus honor and reputation.
    FlagCaptured,
}

pub(crate) fn grant(
    _ctx: &ReducerContext,
    _battleground: &Battleground,
    _character_guid: u64,
    _reward: Reward,
) {
}
