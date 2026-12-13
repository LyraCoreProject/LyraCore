//! silithus.cpp, go_wind_stoneAI. The activating player is the target of
//! each callback, even if someone else is closer when the timer fires.
use super::{
    eventai::{mobility::summon_life_seq, movement, RelayFlagOperation},
    presentation::apply_relay_unit_flags,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_world_entity, helpers::in_same_partition, loot,
    time,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_PLAYER;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration};

fn spawn_lines(entry: u32) -> Option<[u32; 4]> {
    match entry {
        15209 | 15211 | 15212 | 15307 => Some([10686, 10694, 10695, 10696]),
        15206 | 15207 | 15208 | 15220 => Some([10801, 10802, 10803, 10804]),
        15203..=15205 | 15305 => Some([10805, 10806, 10807, 10810]),
        _ => None,
    }
}

#[derive(SpacetimeType, Debug, PartialEq)]
pub enum WindStoneAction {
    Face,
    Speak(u32),
    Attack,
}

fn callbacks(lines: [u32; 4], roll: u32) -> [(i64, WindStoneAction); 3] {
    use WindStoneAction::*;
    [
        (1500, Face),
        (1600, Speak(lines[(roll % 4) as usize])),
        (8000, Attack),
    ]
}

#[table(accessor = game_wind_stone_intro, scheduled(advance_wind_stone_intro))]
pub struct WindStoneIntro {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub action: WindStoneAction,
}
crate::outside_table_catalog!(game_wind_stone_intro);

pub(super) fn on_summoned(ctx: &ReducerContext, player: u64, actor: u64, entry: u32) {
    let Some(lines) = spawn_lines(entry) else {
        return;
    };
    if !ctx
        .db
        .game_world_entity()
        .guid()
        .find(player)
        .is_some_and(|u| u.is_player())
    {
        return;
    }
    let life = summon_life_seq(ctx, actor);
    if life == 0 {
        return;
    }
    // All twelve templates have static_flags1 0x20. The importer only
    // restores immunity when EventAI itself supplies the matching clear.
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_PLAYER, RelayFlagOperation::Add);
    let now = time::now(ctx);
    for (delay_ms, action) in callbacks(lines, ctx.random()) {
        let at = now + TimeDuration::from_micros(delay_ms * 1000);
        ctx.db.game_wind_stone_intro().insert(WindStoneIntro {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(ctx, at),
            actor,
            life,
            player,
            action,
        });
    }
}

#[reducer]
pub fn advance_wind_stone_intro(ctx: &ReducerContext, row: WindStoneIntro) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_wind_stone_intro()
            .scheduled_id()
            .delete(row.scheduled_id)
        || summon_life_seq(ctx, row.actor) != row.life
    {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(actor) = entities
        .guid()
        .find(row.actor)
        .filter(|u| !u.dead && spawn_lines(u.entry).is_some())
    else {
        return;
    };
    // The eight-second immunity expires even if the summoner left the map.
    if row.action == WindStoneAction::Attack {
        let _ =
            apply_relay_unit_flags(ctx, row.actor, IMMUNE_TO_PLAYER, RelayFlagOperation::Remove);
    }
    let Some(player) = entities
        .guid()
        .find(row.player)
        .filter(|u| u.is_player() && in_same_partition(u, actor.map_id, actor.instance_id))
    else {
        return;
    };
    match row.action {
        WindStoneAction::Face => {
            let _ = movement::apply_relay_facing(ctx, actor.guid, Some(player.guid));
        }
        WindStoneAction::Speak(text) => dialogue::say_to(ctx, actor, text, player.guid),
        WindStoneAction::Attack => {
            combat::arm_creature_engagement(ctx, actor.guid, player.guid, false);
            loot::tag::record_first_threat(ctx, actor.guid, player.guid);
        }
    }
}

#[test]
fn wind_stone_chooses_once_from_the_summoned_rank_at_spawn() {
    use WindStoneAction::*;
    for (entries, texts) in [
        ([15209, 15212, 15307, 15211], [10686, 10694, 10695, 10696]),
        ([15206, 15220, 15208, 15207], [10801, 10802, 10803, 10804]),
        ([15203, 15204, 15205, 15305], [10805, 10806, 10807, 10810]),
    ] {
        for entry in entries {
            let lines = spawn_lines(entry).unwrap();
            for (roll, text) in texts.into_iter().enumerate() {
                assert_eq!(
                    callbacks(lines, roll as u32),
                    [(1500, Face), (1600, Speak(text)), (8000, Attack)]
                );
            }
        }
    }
    assert_eq!(spawn_lines(15210), None);
    assert_eq!(spawn_lines(15306), None);
}
