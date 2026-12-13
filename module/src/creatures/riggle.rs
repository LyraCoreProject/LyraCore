//! Riggle Bassbait (npcs_special.cpp). The crew is present for five hours,
//! but only the two-hour tournament accepts a Master Angler.
use crate::{
    encounter::dungeons::dialogue,
    game_events, game_world_entity,
    saved_variable::{get, SavedVariable},
    time, WorldEntity,
};
use lyracore_shared::constants::npc_flags::QUESTGIVER;
use spacetimedb::ReducerContext;

pub(crate) const ENTRY: u32 = 15077;
pub(crate) const QUEST: u32 = 8193;
const TOURNAMENT: u32 = 15;

// ObjectMgr.h VAR_STV_FISHING_*. Gossip menu 6421 also reads HAS_WINNER.
const PREV_WIN_TIME: u32 = 30021;
const ANNOUNCE_BEGIN: u32 = 30022;
const ANNOUNCE_OVER: u32 = 30023;
const HAS_WINNER: u32 = 30056;

fn save(ctx: &ReducerContext, variable_id: u32, value: u32) {
    SavedVariable { variable_id, value }.save(ctx);
}

fn reset_due(now: u64, previous_win: u32) -> bool {
    now.saturating_sub(u64::from(previous_win)) > 86_400
}

pub(super) fn on_spawn(ctx: &ReducerContext, npc: &WorldEntity) {
    if npc.entry != ENTRY {
        return;
    }
    if reset_due(time::now_secs(ctx), get(ctx, PREV_WIN_TIME)) {
        save(ctx, ANNOUNCE_BEGIN, 1);
        save(ctx, ANNOUNCE_OVER, 0);
        save(ctx, HAS_WINNER, 0);
    }
    reconcile(ctx);
}

#[derive(Clone, Copy)]
struct Tournament {
    active: bool,
    won: bool,
}

impl Tournament {
    fn read(ctx: &ReducerContext) -> Self {
        Self {
            active: game_events::running(ctx, TOURNAMENT),
            won: get(ctx, HAS_WINNER) != 0,
        }
    }

    fn accepting(self) -> bool {
        self.active && !self.won
    }

    fn record_win(self, now: u32, mut write: impl FnMut(u32, u32)) -> bool {
        if !self.accepting() {
            return false;
        }
        write(PREV_WIN_TIME, now);
        write(HAS_WINNER, 1);
        true
    }

    fn announcement(self, pending: impl Fn(u32) -> bool) -> Option<u32> {
        if self.accepting() && pending(ANNOUNCE_BEGIN) {
            Some(10608)
        } else if !self.active && pending(ANNOUNCE_OVER) {
            Some(10609)
        } else {
            None
        }
    }
}

fn flags(current: u32, open: bool) -> u32 {
    if open {
        current | QUESTGIVER
    } else {
        current & !QUESTGIVER
    }
}

fn set_open(ctx: &ReducerContext, mut npc: WorldEntity, open: bool) -> WorldEntity {
    let next = flags(npc.npc_flags, open);
    if npc.npc_flags != next {
        npc.npc_flags = next;
        return npc.update(ctx);
    }
    npc
}

pub(crate) fn reconcile(ctx: &ReducerContext) {
    for npc in ctx.db.game_world_entity().by_entry().filter(ENTRY) {
        if npc.dead || npc.is_player() {
            continue;
        }
        let tournament = Tournament::read(ctx);
        let npc = set_open(ctx, npc, tournament.accepting());
        if let Some(text) = tournament.announcement(|id| get(ctx, id) != 0) {
            dialogue::zone_yell(ctx, npc, text);
            if tournament.active {
                save(ctx, ANNOUNCE_BEGIN, 0);
            }
            save(ctx, ANNOUNCE_OVER, u32::from(tournament.active));
        }
    }
}

// Reward opcodes can outlive the offer and bypass the NPC flag check.
// Read the realm-wide winner before the item exchange in the same reducer.
pub(crate) fn open(ctx: &ReducerContext) -> bool {
    Tournament::read(ctx).accepting()
}

pub(crate) fn reward(
    ctx: &ReducerContext,
    entry: u32,
    giver: u64,
    player: u64,
    quest: u32,
) -> bool {
    if entry != ENTRY || quest != QUEST {
        return false;
    }
    if !Tournament::read(ctx)
        .record_win(time::now_secs(ctx) as u32, |id, value| save(ctx, id, value))
    {
        return true;
    }
    if let Some(npc) = ctx.db.game_world_entity().guid().find(giver) {
        // Broadcast 10610 is a zone yell whose $N names the winning player.
        dialogue::say_to(ctx, set_open(ctx, npc, false), 10610, player);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crew_keeps_gossip_and_only_offers_before_the_first_reward() {
        let mut current = 3;
        for (active, won, expected) in [
            (false, false, 1),
            (true, false, 3),
            (true, true, 1),
            (false, true, 1),
        ] {
            current = flags(current, Tournament { active, won }.accepting());
            assert_eq!(current, expected);
        }
    }

    #[test]
    fn only_the_first_reward_records_a_time_and_earns_a_yell() {
        let mut saved = std::collections::BTreeMap::new();
        for (active, now, first) in [(false, 10, false), (true, 20, true), (true, 21, false)] {
            let tournament = Tournament {
                active,
                won: saved.get(&HAS_WINNER) == Some(&1),
            };
            assert_eq!(
                tournament.record_win(now, |id, value| {
                    saved.insert(id, value);
                }),
                first
            );
        }
        assert_eq!(saved[&PREV_WIN_TIME], 20);
        assert_eq!(saved[&HAS_WINNER], 1);
    }

    #[test]
    fn winning_does_not_announce_the_end_until_pools_despawn() {
        let announcement = |active, won, pending: fn(u32) -> bool| {
            Tournament { active, won }.announcement(pending)
        };
        let begin = |id| id == ANNOUNCE_BEGIN;
        let over = |id| id == ANNOUNCE_OVER;
        assert_eq!(announcement(false, false, begin), None);
        assert_eq!(announcement(true, false, begin), Some(10608));
        assert_eq!(announcement(true, false, over), None);
        assert_eq!(announcement(true, true, over), None);
        for won in [false, true] {
            assert_eq!(announcement(false, won, over), Some(10609));
            assert_eq!(announcement(false, won, |_| false), None);
        }
    }

    #[test]
    fn respawn_preserves_the_winner_through_one_full_day() {
        assert!(!reset_due(99, 100));
        assert!(!reset_due(86_500, 100));
        assert!(reset_due(86_501, 100));
    }
}
