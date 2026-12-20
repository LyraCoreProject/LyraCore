//! Instance SetData side effects from vMaNGOS d9173eca. Timers belong to a
//! run, even when the creature that started them has already despawned.
use super::*;
use crate::creatures::{
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        movement, FollowInstruction,
    },
    leg::ScriptedMove,
    place_temporary_summon, SummonLocation,
};
use crate::encounter::{EncounterBinding, EncounterSignal, ENCOUNTER_NOT_STARTED};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, TimeDuration};

#[derive(SpacetimeType, Clone, Copy, PartialEq, Eq)]
pub enum InstanceAction {
    Spirit(u32),
    Abomination,
    CloseZiggurat,
    BlackGuard,
    CloseSquare,
    Scepter(u8),
    Nefarius(u8),
    Rookery(u8),
}

#[table(accessor = game_instance_action, scheduled(advance_instance_action),
    index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct InstanceTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance_id: u64,
    pub action: InstanceAction,
}
crate::outside_table_catalog!(game_instance_action);

// MoveAbomnationMob removes the selected spawn even if already fighting.
// The remaining pool survives new aggro notifications and evades.
#[table(accessor = game_slaughter_abomination,
    index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct SlaughterAbomination {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
}
crate::outside_table_catalog!(game_slaughter_abomination);

#[table(accessor = game_scepter_run)]
pub struct ScepterRun {
    #[primary_key]
    pub instance_id: u64,
    pub champion_guid: u64,
    pub state: u32,
    #[default(0i64)]
    pub deadline_micros: i64,
}
crate::outside_table_catalog!(game_scepter_run);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_instance_action().by_instance().delete(instance);
    ctx.db
        .game_slaughter_abomination()
        .by_instance()
        .delete(instance);
    ctx.db.game_scepter_run().instance_id().delete(instance);
}

fn cancel(ctx: &ReducerContext, instance: u64, action: InstanceAction) {
    let rows = ctx.db.game_instance_action();
    for row in rows
        .by_instance()
        .filter(instance)
        .filter(|r| r.action == action)
    {
        rows.scheduled_id().delete(row.scheduled_id);
    }
}

pub(super) fn arm(ctx: &ReducerContext, instance: u64, action: InstanceAction, ms: i64) {
    cancel(ctx, instance, action);
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(ms * 1000))
        .unwrap_or(now);
    ctx.db.game_instance_action().insert(InstanceTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        instance_id: instance,
        action,
    });
}

fn members(
    ctx: &ReducerContext,
    instance: u64,
    entry: u32,
) -> impl Iterator<Item = WorldEntity> + '_ {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(move |unit| unit.instance_id == instance && !unit.is_player() && !unit.dead)
}

fn native(signal: EncounterSignal) -> Result<u8, String> {
    match signal {
        EncounterSignal::Reset => Ok(ENCOUNTER_NOT_STARTED),
        EncounterSignal::Begin => Ok(ENCOUNTER_IN_PROGRESS),
        EncounterSignal::Fail => Ok(ENCOUNTER_FAILED),
        EncounterSignal::Complete => Ok(ENCOUNTER_DONE),
        EncounterSignal::Special => Ok(4),
        _ => Err(format!("unexpected instance signal {signal:?}")),
    }
}

pub(crate) fn apply(
    ctx: &ReducerContext,
    source: &WorldEntity,
    binding: EncounterBinding,
    signal: EncounterSignal,
) -> Result<(), String> {
    use EncounterBinding::*;
    let instance = source.instance_id;
    let state = native(signal)?;
    let save = |field| upsert_state_row(ctx, instance, key(source.map_id, field), state, 0);
    match binding {
        ScholomanceGandling => {
            save(0);
            if matches!(state, ENCOUNTER_DONE | ENCOUNTER_FAILED) {
                scholomance::open_gates(ctx, source);
            }
        }
        ScholomanceKirtonos => {
            save(7);
            if state == ENCOUNTER_IN_PROGRESS {
                set_object(ctx, source, 175570, false);
            } else if state == ENCOUNTER_FAILED {
                set_object(ctx, source, 175570, true);
                set_object(ctx, source, 175564, false);
            }
        }
        SunkenTempleProtectors if state == ENCOUNTER_DONE => release_priests(ctx, source),
        SunkenTempleProtectors => upsert_state_row(
            ctx,
            instance,
            PROTECTORS,
            state,
            match signal {
                EncounterSignal::Begin => 1,
                EncounterSignal::Fail => 2,
                _ => 0,
            },
        ),
        SunkenTempleJammalan if state == ENCOUNTER_DONE => {
            sunken_temple::release_dragons(ctx, source)
        }
        SunkenTempleJammalan | SunkenTempleEranikus => {
            let field = if binding == SunkenTempleJammalan {
                6
            } else {
                9
            };
            if state == ENCOUNTER_IN_PROGRESS {
                if get_encounter_state(ctx, instance, key(TEMPLE, field)) != state {
                    sunken_temple::aggro(ctx, source);
                }
            } else {
                save(field);
            }
        }
        BlackrockSpireDrakkisath => {
            save(7);
            if state == ENCOUNTER_DONE {
                for door in [175946, 175947] {
                    set_object(ctx, source, door, true);
                }
            }
        }
        BlackrockDepthsFlamelash => {
            save(43);
            for rune in 170578..=170584 {
                let action = InstanceAction::Spirit(rune);
                set_object(ctx, source, rune, state == ENCOUNTER_IN_PROGRESS);
                if state == ENCOUNTER_IN_PROGRESS {
                    arm(ctx, instance, action, 5000);
                } else {
                    cancel(ctx, instance, action);
                }
            }
            if state != ENCOUNTER_IN_PROGRESS {
                for spirit in members(ctx, instance, 9178) {
                    if state != ENCOUNTER_DONE || !spirit.in_combat() {
                        mobility::force_despawn(ctx, spirit.guid, 0)?;
                    }
                }
            }
        }
        BlackrockDepthsBarPatrons if state == ENCOUNTER_FAILED => hostile_bar(ctx, source)?,
        StratholmeRamstein => ramstein(ctx, source, state)?,
        MoltenCoreMagmadar => {
            save(5);
            if state == ENCOUNTER_DONE {
                crate::instance::molten_core::creature_died(ctx, source);
            }
        }
        BlackwingLairRazorgore => {
            crate::instance::blackwing_lair::grethok(ctx, source, state);
        }
        MaraudonLarvaSpewer if state == ENCOUNTER_IN_PROGRESS => {
            let ready = ctx
                .db
                .game_gameobject()
                .by_template_scope()
                .filter((178559u32, 349u32, instance))
                .find(|go| !go.despawned && go.state == 0);
            if let Some(go) = ready {
                crate::native::object::custom_anim(ctx, go.guid, 0);
                mobility::schedule_despawn(ctx, source.guid, 0, 4)?;
            } else {
                mobility::force_despawn(ctx, source.guid, 0)?;
            }
        }
        MaraudonLarvaSpewer => save(0),
        DireMaulKreeg if state == 4 => dire_maul::tribute::died(
            ctx,
            ctx.db
                .game_world_entity()
                .guid()
                .find(source.guid)
                .ok_or("Kreeg disappeared")?,
        ),
        RazorfenDownsGong if state == ENCOUNTER_IN_PROGRESS => {
            crate::gameobject::razorfen_downs::died(ctx, instance, source.entry)
        }
        _ => return Err(format!("unexpected {signal:?} for {binding:?}")),
    }
    Ok(())
}

fn hostile_bar(ctx: &ReducerContext, source: &WorldEntity) -> Result<(), String> {
    let instance = source.instance_id;
    let id = key(230, 100);
    if get_encounter_state(ctx, instance, id) == ENCOUNTER_DONE {
        return Ok(());
    }
    upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 0);
    for entry in crate::encounter::blackrock_depths::bar::PATRONS {
        for unit in members(ctx, instance, entry) {
            apply_relay_faction(ctx, unit.guid, 54, false)?;
            crate::creatures::presentation::apply_relay_stand_state(ctx, unit.guid, 0)?;
            if let Some(patron) = ctx.db.game_world_entity().guid().find(unit.guid) {
                let _ = crate::creatures::rest::play_emote(ctx, patron, 0, 0);
            }
            let revision = eventai::current_definition_revision(ctx, unit.guid);
            let idle = eventai::IdleMovementIntent::RandomAroundHomePosition(
                eventai::RandomMovementIntent { radius_yd: 3 },
            );
            movement::apply(
                ctx,
                unit.guid,
                revision,
                eventai::MovementOperation::SetDefault(eventai::DefaultMovement {
                    idle,
                    always_replace: true,
                }),
            );
        }
    }
    if let Some(rocknot) = living(ctx, source, 9503) {
        if crate::spell::has_aura(ctx, rocknot.guid, 15064) {
            return Ok(());
        }
        dialogue::say_by_guid(ctx, rocknot.guid, 5281);
        mobility::force_despawn(ctx, rocknot.guid, 0)?;
    }
    if let Some(nagmara) = living(ctx, source, 9500) {
        let _ = crate::spell::cast_triggered(
            ctx,
            nagmara.guid,
            15341,
            nagmara.level as u8,
            nagmara.guid,
        );
        mobility::force_despawn(ctx, nagmara.guid, 0)?;
    }
    Ok(())
}

fn spirit(ctx: &ReducerContext, instance: u64, rune: u32) -> Result<(), String> {
    let Some(boss) = members(ctx, instance, 9156).next() else {
        return Ok(());
    };
    if get_encounter_state(ctx, instance, key(230, 43)) != ENCOUNTER_IN_PROGRESS {
        return Ok(());
    }
    let Some(go) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((rune, 230u32, instance))
        .next()
    else {
        return Ok(());
    };
    let action = InstanceAction::Spirit(rune);
    if members(ctx, instance, 9178).count() >= 30 {
        arm(ctx, instance, action, 1000);
        return Ok(());
    }
    arm(
        ctx,
        instance,
        action,
        15000 + i64::from(ctx.random::<u32>() % 15001),
    );
    let guid = place_temporary_summon(
        ctx,
        &boss,
        9178,
        SummonLocation {
            x: go.x,
            y: go.y,
            z: go.z,
            orientation: go.orientation,
            lifetime_ms: 60000,
            despawn: SummonDespawn::TimedOrDead,
        },
    )?;
    movement::apply_relay_walking(ctx, guid, eventai::RelayForcedMovement::Run)?;
    movement::follow(
        ctx,
        guid,
        &boss,
        FollowInstruction {
            offset_bits: 0,
            angle_bits: 0,
            random_angle: false,
        },
    );
    Ok(())
}

fn march(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32), point: u32) -> Result<(), String> {
    ScriptedMove {
        to,
        run: true,
        travel_ms: 0,
        pathfinding: point == 0,
        inform_point: Some(point),
    }
    .start(ctx, guid)
}

fn reinforcement(ctx: &ReducerContext, owner: &WorldEntity, entry: u32) -> Result<u64, String> {
    let offset = || (ctx.random::<u32>() % 3001) as f32 / 1000.;
    let (x, y, z, orientation, home, facing): (_, _, _, _, (f32, f32, f32), f32) = match entry {
        10439 => (
            4032.35,
            -3380.567,
            119.73957,
            4.7614,
            (4033.009, -3404.3293, 115.3554),
            4.78897,
        ),
        10394 => (
            4032.84 + (ctx.random::<u32>() % 3) as f32,
            -3380.567 + (ctx.random::<u32>() % 3) as f32,
            119.73957,
            4.7614,
            (4033.34, -3419.75, 116.35),
            4.8,
        ),
        _ => {
            let angle = offset() * std::f32::consts::TAU / 3.;
            let radius = offset() * 10. / 3.;
            (
                3929.6 + offset(),
                -3384.3 + offset(),
                120.,
                4.88,
                (
                    4012. + radius * angle.cos(),
                    -3418.92 + radius * angle.sin(),
                    117.294,
                ),
                offset() * 2.,
            )
        }
    };
    let guid = place_temporary_summon(
        ctx,
        owner,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 1800000,
            despawn: SummonDespawn::TimedOrDead,
        },
    )?;
    let revision = eventai::current_definition_revision(ctx, guid);
    let pose = eventai::HomePose {
        x: home.0.to_bits(),
        y: home.1.to_bits(),
        z: home.2.to_bits(),
        facing: facing.to_bits(),
    };
    movement::apply(
        ctx,
        guid,
        revision,
        eventai::MovementOperation::SetHome(eventai::HomePosition::Provided(pose)),
    );
    if entry == 11030 {
        let idle =
            eventai::IdleMovementIntent::RandomAroundHomePosition(eventai::RandomMovementIntent {
                radius_yd: 5,
            });
        movement::apply(
            ctx,
            guid,
            revision,
            eventai::MovementOperation::ReplaceIdle(idle),
        );
        march(ctx, guid, (3941.29, -3394.84, 119.69), 1)?;
    } else {
        march(ctx, guid, home, 0)?;
    }
    Ok(guid)
}

fn ramstein(ctx: &ReducerContext, source: &WorldEntity, state: u8) -> Result<(), String> {
    use InstanceAction::*;
    let instance = source.instance_id;
    let id = key(329, 4);
    if state == ENCOUNTER_IN_PROGRESS
        && get_encounter_state(ctx, instance, key(329, 8)) == ENCOUNTER_IN_PROGRESS
    {
        return Ok(());
    }
    let prior = get_encounter_state(ctx, instance, id);
    upsert_state_row(ctx, instance, id, state, 0);
    match state {
        4 => {
            set_object(ctx, source, 175374, false);
            arm(ctx, instance, Abomination, 20000);
        }
        ENCOUNTER_FAILED => {
            set_object(ctx, source, 175374, true);
            cancel(ctx, instance, Abomination);
        }
        ENCOUNTER_IN_PROGRESS
            if get_encounter_state(ctx, instance, key(329, 8)) == ENCOUNTER_DONE
                || living(ctx, source, 10439).is_some() =>
        {
            set_object(ctx, source, 175374, false)
        }
        ENCOUNTER_IN_PROGRESS
            if [10416, 10417]
                .into_iter()
                .all(|e| living(ctx, source, e).is_none()) =>
        {
            if let Some(baron) = living(ctx, source, 10440) {
                dialogue::say(ctx, baron, 6398);
            }
            set_object(ctx, source, 175405, true);
            // Summoning can re-enter SetData through combat callbacks.
            upsert_state_row(ctx, instance, key(329, 8), ENCOUNTER_IN_PROGRESS, 0);
            if let Err(error) = reinforcement(ctx, source, 10439) {
                upsert_state_row(ctx, instance, key(329, 8), ENCOUNTER_NOT_STARTED, 0);
                return Err(error);
            }
            upsert_state_row(ctx, instance, key(329, 8), ENCOUNTER_DONE, 0);
            arm(ctx, instance, CloseZiggurat, 5000);
        }
        ENCOUNTER_DONE if prior != ENCOUNTER_DONE => {
            cancel(ctx, instance, CloseZiggurat);
            set_object(ctx, source, 175358, true);
            arm(ctx, instance, CloseSquare, 91000);
            arm(ctx, instance, BlackGuard, 60000);
            for _ in 0..34 {
                if let Err(error) = reinforcement(ctx, source, 11030) {
                    spacetimedb::log::warn!("Mindless Undead in {instance}: {error}");
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn slaughter(ctx: &ReducerContext, instance: u64, action: InstanceAction) -> Result<(), String> {
    use InstanceAction::*;
    match action {
        Abomination => {
            let selected = ctx.db.game_slaughter_abomination();
            let choices: Vec<_> = [10416, 10417]
                .into_iter()
                .flat_map(|entry| members(ctx, instance, entry))
                .filter(|unit| selected.creature_guid().find(unit.guid).is_none())
                .collect();
            if !choices.is_empty() {
                let unit = &choices[ctx.random::<u32>() as usize % choices.len()];
                let delay = if unit.entry == 10416 {
                    45000
                } else {
                    35000 + i64::from(ctx.random::<u32>() % 5001)
                };
                arm(ctx, instance, Abomination, delay);
                selected.insert(SlaughterAbomination {
                    creature_guid: unit.guid,
                    instance_id: instance,
                });
                if !unit.in_combat() {
                    march(ctx, unit.guid, (4037.194, -3473.742, 121.73881), 0)?;
                }
            }
        }
        CloseZiggurat => {
            set_object_in(ctx, 329, instance, 175405, false);
            if let Some(boss) = members(ctx, instance, 10439).next() {
                dialogue::say(ctx, boss, 6425);
            }
        }
        CloseSquare => set_object_in(ctx, 329, instance, 175358, false),
        BlackGuard => {
            if let Some(baron) = members(ctx, instance, 10440).next() {
                for index in 0..5 {
                    match reinforcement(ctx, &baron, 10394) {
                        Ok(guid) if index == 0 => dialogue::say_by_guid(ctx, guid, 6415),
                        Err(error) => spacetimedb::log::warn!("Black Guard in {instance}: {error}"),
                        _ => {}
                    }
                }
                for door in [175405, 175796] {
                    set_object(ctx, &baron, door, true);
                }
                apply_relay_unit_flags(ctx, baron.guid, 0x02000002, RelayFlagOperation::Remove)?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

// boss_victor_nefarius.cpp::LoadScepterRun resumes the remaining clock.
// An unloaded map does not tick or replay taunts on the next visit.
#[derive(SpacetimeType)]
pub struct SavedScepter {
    champion_guid: u64,
    state: u32,
    remaining_micros: i64,
}

pub(crate) fn save_scepter(ctx: &ReducerContext, instance: u64) -> Option<SavedScepter> {
    let run = ctx.db.game_scepter_run().instance_id().find(instance)?;
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let remaining_micros = if run.state == ACTIVE {
        run.deadline_micros.saturating_sub(now).clamp(0, DURATION)
    } else {
        0
    };
    Some(SavedScepter {
        champion_guid: run.champion_guid,
        state: if run.state == ACTIVE && remaining_micros == 0 {
            FAILED
        } else {
            run.state
        },
        remaining_micros,
    })
}

impl SavedScepter {
    pub(crate) fn restore(self, ctx: &ReducerContext, instance: u64) {
        let deadline_micros = if self.state == ACTIVE {
            crate::time::now(ctx).to_micros_since_unix_epoch() + self.remaining_micros
        } else {
            0
        };
        ctx.db.game_scepter_run().insert(ScepterRun {
            instance_id: instance,
            champion_guid: self.champion_guid,
            state: self.state,
            deadline_micros,
        });
        let next = match self.state {
            PREPARED => Some((0, 1)),
            ACTIVE => next_scepter_step(self.remaining_micros),
            _ => None,
        };
        if let Some((step, delay_ms)) = next {
            arm(ctx, instance, InstanceAction::Scepter(step), delay_ms);
        }
    }
}

pub(crate) fn scepter_state(ctx: &ReducerContext, instance: u64) -> u32 {
    ctx.db
        .game_scepter_run()
        .instance_id()
        .find(instance)
        .map_or(0, |run| run.state)
}

fn reward(state: u32, champion: u64, player: u64, criterion: u32) -> bool {
    champion != 0
        && match criterion {
            1 => state == 2,
            2 => state == 3 && champion == player,
            _ => false,
        }
}

pub(crate) fn scepter_criterion(
    ctx: &ReducerContext,
    instance: u64,
    player: u64,
    criterion: u32,
) -> bool {
    ctx.db
        .game_scepter_run()
        .instance_id()
        .find(instance)
        .is_some_and(|run| reward(run.state, run.champion_guid, player, criterion))
}

pub(crate) fn accept_scepter(ctx: &ReducerContext, player: u64) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(player)
        .filter(|u| u.map_id == 469 && u.instance_id != 0)
    else {
        return;
    };
    let instance = unit.instance_id;
    let rows = ctx.db.game_scepter_run();
    let existing = rows.instance_id().find(instance);
    let (state, champion) = existing.map_or((0, 0), |row| (row.state, row.champion_guid));
    let Some(champion_guid) = reserve(state, champion, player) else {
        crate::quest::fail_incomplete(ctx, player, 8730);
        return;
    };
    if state == 0 {
        rows.insert(ScepterRun {
            instance_id: instance,
            champion_guid,
            state: PREPARED,
            deadline_micros: 0,
        });
        arm(ctx, instance, InstanceAction::Scepter(0), 1);
    }
    crate::raid_lockout::bind_player(ctx, player, 469, instance);
}

pub(crate) fn vael_engaged(ctx: &ReducerContext, instance: u64) {
    if scepter_state(ctx, instance) == 0 {
        ctx.db.game_scepter_run().insert(ScepterRun {
            instance_id: instance,
            champion_guid: 0,
            deadline_micros: 0,
            state: 2,
        });
    }
}

pub(crate) fn nefarian_died(ctx: &ReducerContext, instance: u64) {
    let rows = ctx.db.game_scepter_run();
    let Some(mut run) = rows.instance_id().find(instance) else {
        return;
    };
    let champion_present = ctx
        .db
        .game_world_entity()
        .guid()
        .find(run.champion_guid)
        .is_some_and(|player| {
            player.is_player() && player.instance_id == instance && player.map_id == 469
        });
    let remaining = run.deadline_micros - crate::time::now(ctx).to_micros_since_unix_epoch();
    run.state = outcome(run.state, remaining, || {
        champion_present && crate::quest::quest_is_incomplete(ctx, run.champion_guid, 8730)
    });
    rows.instance_id().update(run);
}

// boss_victor_nefarius.cpp::UpdateAI uses strict timer comparisons.
fn nefarius_line(step: u8) -> Option<(u32, i64)> {
    match step {
        0 => Some((9907, 7001)),
        1 => Some((9845, 4001)),
        _ => None,
    }
}

#[test]
fn nefarius_finishes_both_lines_before_aggro() {
    assert_eq!(nefarius_line(0), Some((9907, 7001)));
    assert_eq!(nefarius_line(1), Some((9845, 4001)));
    assert_eq!(nefarius_line(2), None);
}

pub(crate) fn start_nefarius(ctx: &ReducerContext, instance: u64) {
    if !ctx
        .db
        .game_instance_action()
        .by_instance()
        .filter(instance)
        .any(|r| matches!(r.action, InstanceAction::Nefarius(_)))
    {
        arm(ctx, instance, InstanceAction::Nefarius(0), 1001);
    }
}

pub(crate) fn cancel_nefarius(ctx: &ReducerContext, instance: u64) {
    for step in 0..=2 {
        cancel(ctx, instance, InstanceAction::Nefarius(step));
    }
}

fn nefarius(ctx: &ReducerContext, instance: u64, step: u8) -> Result<(), String> {
    use crate::creatures::blackwing::victor;

    let Some(boss) = members(ctx, instance, 10162)
        .find(|unit| victor::permanent(ctx, unit) && !unit.in_combat())
    else {
        return Ok(());
    };
    if let Some((line, delay)) = nefarius_line(step) {
        dialogue::say_by_guid(ctx, boss.guid, line);
        arm(ctx, instance, InstanceAction::Nefarius(step + 1), delay);
        Ok(())
    } else {
        victor::begin_battle(ctx, &boss)
    }
}

fn scepter(ctx: &ReducerContext, instance: u64, step: u8) {
    let rows = ctx.db.game_scepter_run();
    let Some(mut run) = rows.instance_id().find(instance) else {
        return;
    };
    if !matches!(run.state, ACTIVE | PREPARED) {
        return;
    }
    let speaker = members(ctx, instance, 10162).next();
    let say = |text| {
        if let Some(unit) = &speaker {
            dialogue::say_by_guid(ctx, unit.guid, text)
        }
    };
    match step {
        0 => {
            run.state = ACTIVE;
            run.deadline_micros = crate::time::now(ctx).to_micros_since_unix_epoch() + DURATION;
            say(11267);
        }
        1..=5 => {
            say(11213 + u32::from(step));
            if step == 1 {
                say(11230);
            }
        }
        _ => {
            run.state = FAILED;
            say(11219);
            say(11231);
            rows.instance_id().update(run);
            return;
        }
    }
    rows.instance_id().update(run);
    arm(
        ctx,
        instance,
        InstanceAction::Scepter(step + 1),
        SCEPTER_INTERVALS[usize::from(step)] / 1000,
    );
}

// Five taunts at 25, 75, 125, 175 and 225 minutes, then failure at five hours.
const SCEPTER_INTERVALS: [i64; 6] = [
    25 * MINUTE,
    50 * MINUTE,
    50 * MINUTE,
    50 * MINUTE,
    50 * MINUTE,
    75 * MINUTE,
];

fn next_scepter_step(remaining_micros: i64) -> Option<(u8, i64)> {
    let mut elapsed = DURATION - remaining_micros;
    for (index, interval) in SCEPTER_INTERVALS.into_iter().enumerate() {
        if elapsed < interval {
            return Some((index as u8 + 1, (interval - elapsed + 999) / 1000));
        }
        elapsed -= interval;
    }
    None
}

#[reducer]
pub fn advance_instance_action(ctx: &ReducerContext, timer: InstanceTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_instance_action()
        .scheduled_id()
        .delete(timer.scheduled_id);
    let instance = timer.instance_id;
    let map = match timer.action {
        InstanceAction::Rookery(_) => blackrock_spire::MAP,
        InstanceAction::Spirit(_) => 230,
        InstanceAction::Scepter(_) | InstanceAction::Nefarius(_) => 469,
        _ => 329,
    };
    if !crate::instance::run_is_live(ctx, instance, map) {
        return;
    }
    let result = match timer.action {
        InstanceAction::Rookery(wave) => {
            return blackrock_spire::rookery::advance(ctx, instance, wave)
        }
        InstanceAction::Spirit(rune) => spirit(ctx, instance, rune),
        InstanceAction::Scepter(step) => return scepter(ctx, instance, step),
        InstanceAction::Nefarius(step) => nefarius(ctx, instance, step),
        action => slaughter(ctx, instance, action),
    };
    if let Err(error) = result {
        spacetimedb::log::warn!("Instance {instance}: {error}");
    }
}

#[test]
fn scepter_failure_rewards_the_raid_but_only_the_champion_wins_the_shard() {
    assert!(!reward(2, 0, 10, 1));
    assert!(reward(2, 11, 10, 1));
    assert!(!reward(2, 11, 11, 2));
    assert!(!reward(1, 11, 11, 2));
    assert!(!reward(3, 11, 10, 2));
    assert!(reward(3, 11, 11, 2));
    assert!(!reward(3, 11, 11, 1));
}

const PREPARED: u32 = 4;
const ACTIVE: u32 = 1;
const FAILED: u32 = 2;
const WON: u32 = 3;
const MINUTE: i64 = 60_000_000;
const DURATION: i64 = 300 * MINUTE;

fn reserve(state: u32, champion: u64, player: u64) -> Option<u64> {
    match state {
        0 => Some(player),
        PREPARED => Some(champion),
        _ => None,
    }
}

fn outcome(state: u32, remaining: i64, eligible: impl FnOnce() -> bool) -> u32 {
    if state == ACTIVE && remaining > 0 && eligible() {
        WON
    } else {
        FAILED
    }
}

#[test]
fn preparation_binds_later_acceptors_without_replacing_the_champion() {
    assert_eq!(reserve(0, 0, 17), Some(17));
    assert_eq!(reserve(PREPARED, 17, 31), Some(17));
    for state in [ACTIVE, FAILED, WON] {
        assert_eq!(reserve(state, 17, 31), None);
    }
}

#[test]
fn nefarian_requires_the_eligible_champion_before_five_hours() {
    assert_eq!(outcome(PREPARED, 1, || true), FAILED);
    assert_eq!(outcome(ACTIVE, 0, || true), FAILED);
    assert_eq!(outcome(ACTIVE, 1, || false), FAILED);
    assert_eq!(outcome(ACTIVE, 1, || true), WON);
    assert_eq!(next_scepter_step(DURATION), Some((1, 25 * 60_000)));
    assert_eq!(next_scepter_step(275 * MINUTE), Some((2, 50 * 60_000)));
    assert_eq!(next_scepter_step(75 * MINUTE), Some((6, 75 * 60_000)));
    assert_eq!(next_scepter_step(1), Some((6, 1)));
    assert_eq!(next_scepter_step(0), None);
}

#[test]
fn the_shard_is_personal_but_a_failed_runs_letter_is_shared() {
    assert!(!reward(FAILED, 0, 31, 1));
    assert!(reward(FAILED, 17, 31, 1));
    assert!(!reward(FAILED, 17, 17, 2));
    assert!(reward(WON, 17, 17, 2));
    assert!(!reward(WON, 17, 31, 2));
    assert!(!reward(WON, 17, 17, 1));
}
