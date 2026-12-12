//! vMaNGOS stratholme.cpp GOHello_go_gauntlet_gate and instance_stratholme.cpp
//! TYPE_BARON_RUN. The rescue is separate from Baron's own EventAI encounter.
use lyracore_shared::constants::npc_flags;
use spacetimedb::{log, reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::{game_gameobject, game_world_entity, players_in, run_is_live};
use crate::creatures::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    leg::ScriptedMove,
    place_temporary_summon,
    presentation::apply_relay_npc_flags,
    SummonLocation,
};
use crate::encounter::{
    get_encounter_state, set_encounter_state, ENCOUNTER_DONE, ENCOUNTER_FAILED,
    ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
};
use crate::{quest, spell, time};

const MAP: u32 = 329;
const GATE: u32 = 175357;
const CAGE: u32 = 181071;
const BARON: u32 = 10440;
const YSIDA_TRIGGER: u32 = 16100;
const YSIDA: u32 = 16031;
const DEAD_MANS_PLEA: u32 = 8945;
const MINUTE: i64 = 60_000_000;
const ULTIMATUM: [u32; 4] = [27861, 27863, 27864, 27865];

#[table(accessor = game_stratholme_ultimatum, scheduled(advance_ultimatum))]
pub struct StratholmeUltimatum {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance_id: u64,
    pub deadline_micros: i64,
    pub ysida_guid: u64,
}

pub(super) fn clear_instance(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_stratholme_ultimatum()
        .instance_id()
        .delete(instance);
}

fn start_deadline(state: u8, now: i64) -> Option<i64> {
    (state == ENCOUNTER_NOT_STARTED).then(|| now + 45 * MINUTE)
}

crate::game_hook!(on_go_used, fn gauntlet_gate_used(ctx, payload) {
    let instance = payload.instance_id;
    if payload.go_entry != GATE || instance == 0 || !run_is_live(ctx, instance, MAP) {
        return;
    }
    if !ctx.db.game_world_entity().guid().find(payload.user_guid)
        .is_some_and(|user| user.is_player() && user.map_id == MAP && user.instance_id == instance)
    {
        return;
    }
    let Some(deadline) = start_deadline(
        get_encounter_state(ctx, instance, GATE),
        time::now(ctx).to_micros_since_unix_epoch(),
    ) else {
        return;
    };
    record(ctx, instance, ENCOUNTER_IN_PROGRESS);
    let ysida = summon_ysida(ctx, instance);
    warn_players(ctx, instance, ULTIMATUM[0]);
    schedule(ctx, instance, ysida, deadline, 10);
});

fn record(ctx: &ReducerContext, instance: u64, state: u8) {
    set_encounter_state(ctx, instance, GATE, state).expect("gate entry is outside reserved IDs");
}

fn summon_ysida(ctx: &ReducerContext, instance: u64) -> u64 {
    let Some(trigger) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(YSIDA_TRIGGER)
        .find(|unit| unit.map_id == MAP && unit.instance_id == instance)
    else {
        return 0;
    };
    place_temporary_summon(
        ctx,
        &trigger,
        YSIDA,
        SummonLocation {
            x: 4044.163,
            y: -3334.2,
            z: 115.0596,
            orientation: 4.2,
            lifetime_ms: 3_600_000,
            despawn: SummonDespawn::TimedOrDead,
        },
    )
    .unwrap_or_else(|error| {
        log::warn!("Stratholme {instance} could not summon Ysida: {error}");
        0
    })
}

fn warn_players(ctx: &ReducerContext, instance: u64, spell_id: u32) {
    for guid in players_in(ctx, MAP, instance) {
        if spell::has_aura(ctx, guid, spell_id) {
            continue;
        }
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        if let Err(error) = spell::cast_triggered(ctx, guid, spell_id, unit.level as u8, guid) {
            log::warn!("Stratholme spell {spell_id} failed on {guid}: {error}");
        }
    }
}

fn schedule(
    ctx: &ReducerContext,
    instance_id: u64,
    ysida_guid: u64,
    deadline_micros: i64,
    minutes_left: i64,
) {
    let due = Timestamp::from_micros_since_unix_epoch(deadline_micros - minutes_left * MINUTE);
    ctx.db
        .game_stratholme_ultimatum()
        .insert(StratholmeUltimatum {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(ctx, due),
            instance_id,
            deadline_micros,
            ysida_guid,
        });
}

#[derive(Debug, Eq, PartialEq)]
enum Step {
    Warn(u32, i64),
    Rescue,
    Fail,
}

// Use the original deadline even when the scheduler is late or Baron dies
// before the overdue timeout callback can run.
fn step(remaining: i64, baron_dead: bool) -> Step {
    if remaining <= 0 {
        Step::Fail
    } else if baron_dead {
        Step::Rescue
    } else if remaining <= MINUTE {
        Step::Warn(ULTIMATUM[3], 0)
    } else if remaining <= 5 * MINUTE {
        Step::Warn(ULTIMATUM[2], 1)
    } else {
        Step::Warn(ULTIMATUM[1], 5)
    }
}

#[reducer]
pub fn advance_ultimatum(ctx: &ReducerContext, timer: StratholmeUltimatum) {
    if time::scheduler_authorized(ctx) {
        advance(ctx, timer, false);
    }
}

crate::game_hook!(on_creature_death, fn baron_died(ctx, payload) {
    if payload.entry == BARON {
        if let Some(timer) = ctx.db.game_stratholme_ultimatum().instance_id().find(payload.instance_id) {
            advance(ctx, timer, true);
        }
    }
});

fn advance(ctx: &ReducerContext, timer: StratholmeUltimatum, baron_dead: bool) {
    let instance = timer.instance_id;
    if !run_is_live(ctx, instance, MAP)
        || get_encounter_state(ctx, instance, GATE) != ENCOUNTER_IN_PROGRESS
        || !ctx
            .db
            .game_stratholme_ultimatum()
            .scheduled_id()
            .delete(timer.scheduled_id)
    {
        return;
    }
    let remaining = timer.deadline_micros - time::now(ctx).to_micros_since_unix_epoch();
    let rescued = match step(remaining, baron_dead) {
        Step::Warn(spell_id, next) => {
            schedule(ctx, instance, timer.ysida_guid, timer.deadline_micros, next);
            warn_players(ctx, instance, spell_id);
            return;
        }
        Step::Rescue => true,
        Step::Fail => false,
    };
    record(
        ctx,
        instance,
        if rescued {
            ENCOUNTER_DONE
        } else {
            ENCOUNTER_FAILED
        },
    );
    for mut cage in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((CAGE, MAP, instance))
    {
        cage.state = 1;
        cage.respawn_at_micros = 0;
        cage.update(ctx);
    }
    if rescued {
        for player in players_in(ctx, MAP, instance) {
            spell::strip_spell_auras(ctx, player, &ULTIMATUM);
            if quest::quest_is_incomplete(ctx, player, DEAD_MANS_PLEA) {
                quest::on_creature_killed(ctx, player, YSIDA);
            }
        }
    }
    let guid = timer.ysida_guid;
    if guid == 0
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| unit.entry == YSIDA && unit.instance_id == instance && !unit.dead)
    {
        return;
    }
    if rescued {
        if let Err(error) = free_ysida(ctx, guid) {
            log::warn!("Stratholme {instance} could not free Ysida: {error}");
        }
    } else {
        // Deathtouch (5) is a self-kill with no player kill rewards.
        crate::combat::force_creature_death(ctx, guid);
    }
}

fn free_ysida(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    apply_relay_npc_flags(
        ctx,
        guid,
        npc_flags::GOSSIP | npc_flags::QUESTGIVER,
        RelayFlagOperation::Add,
    )?;
    ScriptedMove {
        to: (4041.2, -3339.0, 115.1),
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    }
    .start(ctx, guid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gauntlet_gate_starts_one_forty_five_minute_run() {
        assert_eq!(
            start_deadline(ENCOUNTER_NOT_STARTED, 123),
            Some(2_700_000_123)
        );
        for state in [ENCOUNTER_IN_PROGRESS, ENCOUNTER_FAILED, ENCOUNTER_DONE] {
            assert_eq!(start_deadline(state, 123 + MINUTE), None);
        }
    }

    #[test]
    fn ultimatum_warnings_keep_the_original_deadline() {
        assert_eq!(step(10 * MINUTE, false), Step::Warn(27863, 5));
        assert_eq!(step(5 * MINUTE, false), Step::Warn(27864, 1));
        assert_eq!(step(MINUTE, false), Step::Warn(27865, 0));
        assert_eq!(step(1, false), Step::Warn(27865, 0));
        assert_eq!(step(0, false), Step::Fail);
    }

    #[test]
    fn baron_must_die_before_the_ultimatum_expires() {
        assert_eq!(step(45 * MINUTE, true), Step::Rescue);
        assert_eq!(step(1, true), Step::Rescue);
        assert_eq!(step(0, true), Step::Fail);
        assert_eq!(step(-MINUTE, true), Step::Fail);
    }
}
