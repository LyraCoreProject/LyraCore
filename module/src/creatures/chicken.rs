//! CLUCK! (npcs_special.cpp, npc_chicken_cluck). The player supplies the
//! quest status, but all visitors share the chicken's questgiver window.
use super::{
    eventai::RelayFlagOperation,
    presentation::{apply_relay_faction, apply_relay_npc_flags, restore_faction},
};
use crate::{encounter::dungeons::dialogue, game_world_entity, quest, time, WorldEntity};
use lyracore_protocol::messages::vanilla::TextEmote;
use lyracore_shared::constants::npc_flags::QUESTGIVER;
use spacetimedb::{rand::Rng, reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(super) const ENTRY: u32 = 620;
const QUEST: u32 = 3861;

#[table(
    accessor = game_chicken_reset,
    name = "volatile_game_chicken_reset",
    scheduled(expire_chicken),
)]
pub struct ChickenReset {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
}
crate::outside_table_catalog!(game_chicken_reset);

fn response(
    emote: TextEmote,
    roll: impl FnOnce() -> u32,
    attempt: impl FnOnce() -> Option<quest::CharacterQuest>,
    complete: impl FnOnce(&quest::CharacterQuest) -> bool,
) -> Option<u32> {
    match emote {
        TextEmote::Chicken => (roll() == 0 && attempt().is_none()).then_some(4714),
        TextEmote::Cheer => {
            let row = attempt()?;
            // RewardQuest leaves this nonrepeatable quest COMPLETE after removing the feed.
            (row.rewarded || (row.is_active() && complete(&row))).then_some(5170)
        }
        _ => None,
    }
}

pub(super) fn receive(ctx: &ReducerContext, unit: WorldEntity, player: u64, id: u32) {
    let Ok(emote) = TextEmote::try_from(id) else {
        return;
    };
    let Some(text) = response(
        emote,
        || ctx.rng().gen_range(0..30),
        || quest::character_quest_row(ctx, player, QUEST),
        |row| quest::quest_is_complete(ctx, row),
    ) else {
        return;
    };

    let actor = unit.guid;
    let life = super::current_life_seq(ctx, actor);
    let timers = ctx.db.game_chicken_reset();
    // Repeated successes speak again without restarting the countdown.
    if timers
        .actor()
        .find(actor)
        .is_none_or(|row| row.life != life)
    {
        timers.actor().delete(actor);
        timers.insert(ChickenReset {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(
                ctx,
                time::now(ctx) + TimeDuration::from_micros(20_000_000),
            ),
            actor,
            life,
        });
    }
    let _ = apply_relay_npc_flags(ctx, actor, QUESTGIVER, RelayFlagOperation::Add);
    let _ = apply_relay_faction(ctx, actor, 35, false);
    dialogue::say(ctx, unit, text);
}

fn close(ctx: &ReducerContext, actor: u64) {
    restore_faction(ctx, actor);
    let _ = apply_relay_npc_flags(ctx, actor, QUESTGIVER, RelayFlagOperation::Remove);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == ENTRY && ctx.db.game_chicken_reset().actor().delete(unit.guid) {
        close(ctx, unit.guid);
    }
}

#[reducer]
pub fn expire_chicken(ctx: &ReducerContext, row: ChickenReset) {
    if time::scheduler_authorized(ctx)
        && ctx
            .db
            .game_chicken_reset()
            .scheduled_id()
            .delete(row.scheduled_id)
        && super::current_life_seq(ctx, row.actor) == row.life
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.actor)
            .is_some_and(|unit| unit.entry == ENTRY && !unit.dead)
    {
        close(ctx, row.actor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt() -> quest::CharacterQuest {
        quest::CharacterQuest {
            id: 1,
            character_guid: 2,
            owner_identity: spacetimedb::Identity::from_byte_array([1; 32]),
            quest_entry: QUEST,
            counts: vec![],
            rewarded: false,
            deadline_micros: 0,
            failed: false,
        }
    }

    #[test]
    fn chicken_rolls_before_checking_for_an_absent_quest() {
        for roll in 0..30 {
            assert_eq!(
                response(
                    TextEmote::Chicken,
                    || roll,
                    || {
                        assert_eq!(roll, 0);
                        None
                    },
                    |_| unreachable!()
                ),
                (roll == 0).then_some(4714)
            );
        }
        assert_eq!(
            response(
                TextEmote::Chicken,
                || 0,
                || Some(attempt()),
                |_| unreachable!()
            ),
            None
        );
        assert_eq!(
            response(
                TextEmote::Wave,
                || unreachable!(),
                || unreachable!(),
                |_| unreachable!()
            ),
            None
        );
    }

    #[test]
    fn cheer_accepts_completed_and_rewarded_quests_without_a_roll() {
        let cheer =
            |row, complete| response(TextEmote::Cheer, || unreachable!(), || row, |_| complete);
        assert_eq!(cheer(None, true), None);
        assert_eq!(cheer(Some(attempt()), false), None);
        assert_eq!(cheer(Some(attempt()), true), Some(5170));
        assert_eq!(
            cheer(
                Some(quest::CharacterQuest {
                    failed: true,
                    ..attempt()
                }),
                true
            ),
            None
        );
        assert_eq!(
            cheer(
                Some(quest::CharacterQuest {
                    rewarded: true,
                    ..attempt()
                }),
                false
            ),
            Some(5170)
        );
    }
}
