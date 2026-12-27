//! npc_malfurion_stormrage (sunken_temple.cpp). Trigger 4016 owns player
//! eligibility. The summoned questgiver opens for everyone after his speech.
use super::rest::play_emote;
use crate::{encounter::dungeons::dialogue, game_world_entity, instance, spell, time, WorldEntity};
use lyracore_shared::constants::npc_flags::{GOSSIP, QUESTGIVER};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const ENTRY: u32 = 15362;
const WALLS_TREMBLE: u32 = 11191;
const RESURRECTION: u32 = 20761;
const ROAR: u32 = 15;
const BOW: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Reveal,
    Bow,
    Say(u32),
    Open,
}

// Each delay begins when the preceding action finishes. Reset is a no-op.
const SEQUENCE: &[(i64, Action)] = &[
    (3000, Action::Reveal),
    (1500, Action::Bow),
    (2000, Action::Say(11193)),
    (10000, Action::Say(11194)),
    (10000, Action::Say(11195)),
    (8000, Action::Say(11196)),
    (5000, Action::Open),
];

#[table(accessor = game_malfurion, name = "volatile_game_malfurion", scheduled(advance_malfurion))]
pub struct Malfurion {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_malfurion);

fn schedule(ctx: &ReducerContext, actor: u64, life: u64, step: u8) {
    let Some(&(ms, _)) = SEQUENCE.get(usize::from(step)) else {
        return;
    };
    ctx.db.game_malfurion().insert(Malfurion {
        scheduled_id: 0,
        scheduled_at: time::schedule_time(
            ctx,
            time::now(ctx) + TimeDuration::from_micros(ms * 1000),
        ),
        actor,
        life,
        step,
    });
}

fn begin_appearance(unit: &mut WorldEntity) -> bool {
    unit.npc_flags &= !(GOSSIP | QUESTGIVER);
    instance::is_dungeon_map(unit.map_id)
}

fn open_services(unit: &mut WorldEntity) {
    unit.npc_flags |= GOSSIP | QUESTGIVER;
}

// Install concealment before the initial AOI grant. Remulos's Moonglade
// summon also loses both services, but keeps its own visibility and dialogue.
pub(super) fn prepare(ctx: &ReducerContext, unit: &mut WorldEntity) {
    if unit.entry != ENTRY {
        return;
    }
    ctx.db.game_malfurion().actor().delete(unit.guid);
    if begin_appearance(unit) {
        schedule(ctx, unit.guid, super::current_life_seq(ctx, unit.guid), 0);
    }
}

pub(crate) fn may_hide(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY
}

pub(crate) fn hidden(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    may_hide(unit)
        && ctx
            .db
            .game_malfurion()
            .actor()
            .find(unit.guid)
            .is_some_and(|row| row.step == 0)
}

pub(super) fn on_spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if hidden(ctx, unit) {
        dialogue::say_by_guid(ctx, unit.guid, WALLS_TREMBLE);
    }
}

#[reducer]
pub fn advance_malfurion(ctx: &ReducerContext, row: Malfurion) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_malfurion()
            .scheduled_id()
            .delete(row.scheduled_id)
    {
        return;
    }
    let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|unit| {
            unit.entry == ENTRY
                && !unit.dead
                && super::current_life_seq(ctx, row.actor) == row.life
                && instance::run_is_live(ctx, unit.instance_id, unit.map_id)
        })
    else {
        return;
    };
    match SEQUENCE[usize::from(row.step)].1 {
        Action::Reveal => {
            // Removing the first timer lifted concealment. Grant sight before the roar.
            crate::aoi::refresh_entity(ctx, row.actor);
            let level = unit.level as u8;
            let _ = play_emote(ctx, unit, ROAR, 0);
            if let Err(error) =
                spell::cast_triggered(ctx, row.actor, RESURRECTION, level, row.actor)
            {
                spacetimedb::log::warn!("Malfurion resurrection visual: {error}");
            }
        }
        Action::Bow => {
            let _ = play_emote(ctx, unit, BOW, 0);
        }
        Action::Say(text) => dialogue::say(ctx, unit, text),
        Action::Open => {
            open_services(&mut unit);
            unit.update(ctx);
        }
    }
    schedule(ctx, row.actor, row.life, row.step + 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temple_reveals_before_the_bow_and_opens_five_seconds_after_the_last_line() {
        let mut elapsed = 0;
        let timeline: Vec<_> = SEQUENCE
            .iter()
            .map(|&(delay, action)| {
                elapsed += delay;
                (elapsed, action)
            })
            .collect();
        assert_eq!(
            timeline,
            [
                (3000, Action::Reveal),
                (4500, Action::Bow),
                (6500, Action::Say(11193)),
                (16500, Action::Say(11194)),
                (26500, Action::Say(11195)),
                (34500, Action::Say(11196)),
                (39500, Action::Open),
            ]
        );
    }

    #[test]
    fn both_summons_lose_gossip_and_quests_but_only_the_temple_restores_them() {
        let other = 0x100;
        for (map, temple) in [(109, true), (1, false)] {
            let mut unit = WorldEntity::blank(1, map, 0, [0.0; 4]);
            unit.entry = ENTRY;
            unit.npc_flags = other | GOSSIP | QUESTGIVER;
            let scheduled = begin_appearance(&mut unit);
            assert_eq!(scheduled, temple);
            assert_eq!(unit.npc_flags, other);
            if scheduled {
                open_services(&mut unit);
                assert_eq!(unit.npc_flags, other | GOSSIP | QUESTGIVER);
            }
        }
    }
}
