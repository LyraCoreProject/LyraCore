//! "Plucky" Johnson, Get the Scoop. The shared reveal belongs to the spawn,
//! while the phrase and its event credit belong to each visitor.
use super::{
    eventai::{RelayFlagOperation, ScriptDisplay, ScriptDisplayAction},
    presentation::{
        apply_relay_display, apply_relay_faction, apply_relay_npc_flags, restore_faction,
    },
};
use crate::{game_melee_attack, game_world_entity, quest, time, WorldEntity};
use lyracore_protocol::messages::vanilla::{Emote, TextEmote};
use lyracore_shared::constants::npc_flags::GOSSIP;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(crate) const ENTRY: u32 = 6626;
pub(crate) const QUEST: u32 = 1950;
pub(crate) const ANSWER: u32 = 738;
// Spell 9192 transforms into template 6666. Spell 9220 restores 6626's native model.
const HUMAN: u32 = 6194;

#[table(
    accessor = game_plucky_reset,
    name = "volatile_game_plucky_reset",
    scheduled(expire_plucky),
)]
pub struct PluckyReset {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
}
crate::outside_table_catalog!(game_plucky_reset);

fn reveal(emote: TextEmote, open: bool, incomplete: impl FnOnce() -> bool) -> bool {
    !open
        && match emote {
            TextEmote::Beckon => incomplete(),
            TextEmote::Chicken => true,
            _ => false,
        }
}

fn morph(ctx: &ReducerContext, actor: u64, id: u32) {
    let _ = apply_relay_display(
        ctx,
        actor,
        ScriptDisplay {
            action: ScriptDisplayAction::Morph,
            id,
            from_template: false,
        },
    );
}

pub(super) fn receive(ctx: &ReducerContext, unit: WorldEntity, player: u64, id: u32) {
    let Ok(emote) = TextEmote::try_from(id) else {
        return;
    };
    if !reveal(emote, unit.npc_flags & GOSSIP != 0, || {
        quest::quest_is_incomplete(ctx, player, QUEST)
    }) {
        return;
    }
    // If combat already exhausted the timer, a fresh emote cannot buy two more minutes.
    let remaining = if unit.display_id == HUMAN {
        1
    } else {
        120_000_000
    };
    let actor = unit.guid;
    let _ = apply_relay_faction(ctx, actor, 35, false);
    let _ = apply_relay_npc_flags(ctx, actor, GOSSIP, RelayFlagOperation::Add);
    morph(ctx, actor, HUMAN);
    if emote == TextEmote::Chicken {
        let _ = super::rest::play_emote(ctx, unit, Emote::OneshotWave.as_int(), 0);
    }
    let timers = ctx.db.game_plucky_reset();
    timers.actor().delete(actor);
    timers.insert(PluckyReset {
        scheduled_id: 0,
        scheduled_at: time::schedule_time(
            ctx,
            time::now(ctx) + TimeDuration::from_micros(remaining),
        ),
        actor,
        life: super::current_life_seq(ctx, actor),
    });
}

pub(super) fn reset(ctx: &ReducerContext, actor: u64) {
    ctx.db.game_plucky_reset().actor().delete(actor);
    let _ = apply_relay_npc_flags(ctx, actor, GOSSIP, RelayFlagOperation::Remove);
    restore_faction(ctx, actor);
    morph(ctx, actor, 0);
}

#[reducer]
pub fn expire_plucky(ctx: &ReducerContext, row: PluckyReset) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_plucky_reset()
            .scheduled_id()
            .delete(row.scheduled_id)
        || super::current_life_seq(ctx, row.actor) != row.life
    {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|unit| unit.entry == ENTRY && !unit.dead)
    else {
        return;
    };
    if ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(unit.guid)
        .is_some()
    {
        // With a victim the form lasts until evade, but dialogue closes now.
        let _ = apply_relay_npc_flags(ctx, unit.guid, GOSSIP, RelayFlagOperation::Remove);
    } else {
        crate::combat::swing::evade_one(ctx, unit.guid);
    }
}

fn menu(incomplete: bool) -> (u32, Option<&'static str>) {
    (720, incomplete.then_some("Please tell me the Phrase.."))
}

pub(crate) fn greeting(
    ctx: &ReducerContext,
    npc: &WorldEntity,
    player: u64,
) -> Option<(u32, Option<&'static str>)> {
    (npc.entry == ENTRY && npc.npc_flags & GOSSIP != 0)
        .then(|| menu(quest::quest_is_incomplete(ctx, player, QUEST)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beckon_requires_get_the_scoop_but_chicken_reveals_once_for_anyone() {
        assert!(!reveal(TextEmote::Beckon, false, || false));
        assert!(reveal(TextEmote::Beckon, false, || true));
        assert!(reveal(TextEmote::Chicken, false, || false));
        assert!(!reveal(TextEmote::Wave, false, || true));
        for emote in [TextEmote::Chicken, TextEmote::Beckon] {
            assert!(!reveal(emote, true, || true));
        }
    }

    #[test]
    fn only_an_incomplete_visitor_can_ask_for_the_phrase() {
        assert_eq!(menu(false), (720, None));
        assert_eq!(menu(true), (720, Some("Please tell me the Phrase..")));
    }
}
