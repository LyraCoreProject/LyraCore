//! What one battleground type adds: a new type implements `Rules` and gains an arm in `of`.

use lyracore_shared::battleground::{self as shared, Side};
use spacetimedb::ReducerContext;

use super::rewards::Reward;
use super::tables::{Battleground, BattlegroundPlayer};
use crate::gameobject::GameObject;

/// The lines every battleground type sends at fixed moments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Announcement {
    OneMinute,
    HalfMinute,
    Begun,
    Wins(Side),
}

pub(super) trait Rules {
    /// The Instance exists and nobody is inside: hide what the battleground starts without.
    fn created(&self, ctx: &ReducerContext, battleground: &Battleground);
    /// The preparation is over: open the gates and show what the battle needs.
    fn started(&self, ctx: &ReducerContext, battleground: &Battleground);
    /// One second of a battleground in progress.
    fn tick(&self, ctx: &ReducerContext, battleground: &Battleground, now_micros: i64);
    /// The battleground is over and empty: delete the type's own rows.
    fn destroyed(&self, ctx: &ReducerContext, battleground: &Battleground);
    fn object_used(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
        object: &GameObject,
    );
    /// Returns whether the trigger belongs to the battleground.
    fn area_trigger(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
        trigger_id: u32,
    ) -> bool;
    fn player_killed(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        victim: &BattlegroundPlayer,
    );
    /// `player` has left the roster; its live entity may still stand inside.
    fn player_left(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
    );
    /// An Aura of a spell `watches_aura` names left `player`.
    fn aura_removed(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
        spell_id: u32,
    );
    /// The world states a Character entering the battleground sees.
    fn world_states(&self, ctx: &ReducerContext, battleground: &Battleground) -> Vec<(u32, i32)>;
    /// The `game_graveyard` id a ghost of `side` that died at `at`, x and y, is sent to.
    fn graveyard(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        side: Side,
        at: (f32, f32),
    ) -> u32;
    fn spirit_guide_side(&self, creature_entry: u32) -> Option<Side>;
    /// The flag carriers MSG_BATTLEGROUND_PLAYER_POSITIONS shows a Character of `viewer`.
    fn flag_carriers(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        viewer: Side,
    ) -> Vec<u64>;
    /// The `game_battleground_text` id of an announcement.
    fn text(&self, announcement: Announcement) -> u32;
    /// The bonus honor each Character of the side earns for `reward` in level bracket `bracket`.
    fn bonus_honor(&self, reward: Reward, bracket: u8) -> u32;
    /// A Character took `buff`, which now waits hidden for its respawn time.
    fn buff_taken(&self, _ctx: &ReducerContext, _battleground: &Battleground, _buff: &GameObject) {}
}

pub(super) fn of(kind: u8) -> Option<&'static dyn Rules> {
    match kind {
        shared::WARSONG_GULCH => Some(&super::warsong::Warsong),
        shared::ARATHI_BASIN => Some(&super::arathi::Arathi),
        _ => None,
    }
}

/// Whether a battleground's rules hang on Auras of this spell.
pub(super) fn watches_aura(spell_id: u32) -> bool {
    super::warsong::is_flag_spell(spell_id)
}
