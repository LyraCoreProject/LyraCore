//! npc_disciple_of_naralexAI. The starter matters at the circle, but the
//! escort has no player leash. Only the raptors gate progress on kills.
use super::*;
use crate::combat::reach::bounding_radius;
use crate::creatures::{
    self,
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
        MovementOperation, RelayFlagOperation,
    },
    leg::{self, ScriptedMove},
    presentation::{apply_relay_faction, apply_relay_npc_flags, apply_relay_stand_state},
    tick::game_creature_spline,
    SummonLocation,
};
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission};
use crate::{game_melee_attack, time, world};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, Table};

type Point = (f32, f32, f32);
// script_waypoint 3678. Stop() during the ritual discards duplicate point 31.
const PATH: [Point; 31] = [
    (-134.9, 125.4, -78.1),
    (-125.6, 132.9, -78.4),
    (-113.8, 139.2, -80.9),
    (-109.8, 157.5, -80.2),
    (-108.6, 175.2, -79.7),
    (-108.6, 195.4, -80.6),
    (-111.0, 219.0, -86.5),
    (-102.4, 232.8, -91.5),
    (-82.4, 224.8, -93.5),
    (-73.4, 214.7, -93.2),
    (-67.7, 208.0, -93.3),
    (-43.3, 205.2, -96.3),
    (-34.6, 221.3, -95.8),
    (-32.5, 238.5, -93.5),
    (-42.1, 258.6, -92.8),
    (-54.0, 276.2, -92.8),
    (-48.6, 287.5, -92.4),
    (-47.2, 296.0, -90.8),
    (-35.6, 309.0, -89.7),
    (-23.5, 311.3, -88.6),
    (-8.6, 302.3, -87.4),
    (-1.2, 293.2, -85.5),
    (10.3, 279.2, -85.8),
    (23.1, 264.6, -86.6),
    (31.9, 251.4, -87.6),
    (43.3, 233.0, -87.6),
    (52.2, 208.7, -89.5),
    (78.7, 208.8, -92.8),
    (88.3, 225.2, -94.4),
    (98.7, 239.0, -95.8),
    (114.6, 236.9, -96.0),
];
const POOL: [Point; 7] = [
    (142.7, 254., -102.2),
    (140.5, 219.8, -102.4),
    (92.2, 261.9, -101.5),
    (100.3, 268.6, -102.2),
    (123.8, 271.9, -102.4),
    (151.9, 234.3, -102.5),
    (127.6, 200.8, -101.8),
];
// Disciple and Naralex fly side by side at different heights.
const EXIT: [(f32, f32, f32, f32, f32); 6] = [
    (101., 239.2, -91.2, -90.7, 3.5),
    (91.9, 233.6, -88.7, -85.2, 3.8),
    (84.4, 218.1, -85.3, -80.8, 4.2),
    (77.4, 208.2, -83.1, -77.6, 3.9),
    (63.3, 205.4, -79.9, -74.4, 3.3),
    (33.3, 201.4, -70.3, -65.8, 3.3),
];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum NaralexStep {
    Walk(u8),
    Mark,
    Raptors,
    WaitRaptors,
    Circle,
    Cleanse,
    Vipers,
    WaitCast,
    WaitCombat,
    Ritual,
    Awakening,
    Stir,
    Moccasins,
    Ectoplasm,
    Nightmare,
    Mutanus,
    Warn,
    Wake,
    Thank,
    Stand,
    Transform,
    Fly(u8),
}
use NaralexStep::*;

#[table(accessor = game_naralex_escort, scheduled(advance_naralex))]
pub struct NaralexEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub starter: u64,
    pub naralex: u64,
    pub step: NaralexStep,
    pub due_ms: u64,
    pub potion_ms: u64,
    pub sleep_left_ms: u64,
    pub checked_ms: u64,
    pub summons: Vec<u64>,
}
crate::outside_table_catalog!(game_naralex_escort);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_naralex_escort().instance().delete(instance);
}

fn schedule(ctx: &ReducerContext, delay: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(delay as i64 * 1000),
    )
}

pub(crate) fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    let instance = unit.instance_id;
    let rows = ctx.db.game_naralex_escort();
    if instance == 0
        || unit.dead
        || unit.in_combat()
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || get_encounter_data(ctx, instance, DISCIPLE) != SPECIAL
        || rows.instance().find(instance).is_some()
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(player)
            .is_some_and(|u| u.is_player() && u.map_id == MAP && u.instance_id == instance)
    {
        return;
    }
    let Some(naralex) = living(ctx, unit, 3679) else {
        return;
    };
    let _ = apply_relay_faction(ctx, unit.guid, 250, false);
    let _ = apply_relay_npc_flags(ctx, unit.guid, u32::MAX, RelayFlagOperation::Remove);
    let now = time::now_ms(ctx);
    rows.insert(NaralexEscort {
        scheduled_id: 0,
        scheduled_at: schedule(ctx, 2500),
        instance,
        actor: unit.guid,
        life: creatures::current_life_seq(ctx, unit.guid),
        starter: player,
        naralex: naralex.guid,
        step: Walk(0),
        due_ms: now + 2500,
        potion_ms: now + 5000,
        sleep_left_ms: 5000,
        checked_ms: now,
        summons: Vec::new(),
    });
}

pub(crate) fn aggro(ctx: &ReducerContext, guid: u64, target: u64) {
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| get_encounter_data(ctx, u.instance_id, DISCIPLE) == SPECIAL)
    {
        dialogue::say_to(ctx, unit, 1273, target);
    }
}

fn attacker(ctx: &ReducerContext, row: &NaralexEscort, guid: u64) -> Option<WorldEntity> {
    let origin = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)?;
    if origin.summoner_guid != row.actor {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead && u.instance_id == row.instance)
}

pub(crate) fn died(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_naralex_escort();
    if let Some(row) = rows.actor().find(guid) {
        rows.actor().delete(guid);
        for &id in &row.summons {
            if attacker(ctx, &row, id).is_some() {
                creatures::despawn_creature_entity(ctx, id);
            }
        }
    }
}

fn wave(step: NaralexStep) -> Option<(u32, &'static [Point])> {
    Some(match step {
        Raptors => (
            3636,
            &[
                (-67.851_2, 214.383_1, -93.499),
                (-69.769_71, 211.342_8, -93.450_74),
            ],
        ),
        Vipers => (
            5755,
            &[
                (-52.9, 269.8, -92.8),
                (-58.5, 279.8, -92.8),
                (-49.6, 278.2, -92.8),
            ],
        ),
        Moccasins => (5762, &POOL[4..]),
        Ectoplasm => (5763, &POOL),
        Mutanus => (3654, &POOL[..1]),
        _ => return None,
    })
}

fn direct_attackers(ctx: &ReducerContext, unit: &WorldEntity, row: &mut NaralexEscort) {
    if row.summons.is_empty() {
        return;
    }
    let at = world::position(ctx, unit);
    let reach = 5. + bounding_radius(ctx, unit);
    for id in std::mem::take(&mut row.summons) {
        let Some(add) = attacker(ctx, row, id) else {
            continue;
        };
        row.summons.push(id);
        if add.in_combat() {
            continue;
        }
        let pos = world::position(ctx, &add);
        if (pos.x - at.x).hypot(pos.y - at.y) < reach + bounding_radius(ctx, &add) {
            crate::combat::arm_creature_engagement(ctx, id, unit.guid, true);
        } else if !world::leg_in_flight(
            &add,
            ctx.db.game_creature_spline().guid().find(id).as_ref(),
            time::now_micros(ctx),
        ) {
            let _ = ScriptedMove {
                to: (at.x, at.y, at.z),
                run: matches!(add.entry, 3636 | 5755),
                travel_ms: 0,
                pathfinding: true,
                inform_point: None,
            }
            .start(ctx, id);
        }
    }
}

fn cast(ctx: &ReducerContext, actor: &WorldEntity, id: u32, target: u64) {
    let request = CastRequest::new(actor.guid, id, actor.level as u8, target);
    let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
}

fn movement(ctx: &ReducerContext, actor: u64, op: MovementOperation) {
    eventai::movement::apply(
        ctx,
        actor,
        eventai::current_definition_revision(ctx, actor),
        op,
    );
}

fn casting(ctx: &ReducerContext, actor: u64, enabled: bool) {
    mobility::change_state(ctx, actor, |s| s.set_encounter_melee(!enabled));
    movement(
        ctx,
        actor,
        MovementOperation::SetImmobilized(eventai::ImmobilizationInstruction {
            enabled,
            combat_only: false,
        }),
    );
}

fn speak(ctx: &ReducerContext, guid: u64, line: u32) {
    dialogue::say_by_guid(ctx, guid, line);
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = creatures::rest::play_emote(
            ctx,
            unit,
            if matches!(line, 1257 | 1263) { 25 } else { 1 },
            0,
        );
    }
}

fn reached(point: u8) -> (NaralexStep, u64) {
    match point {
        0 => (Mark, 5000),
        7 => (Raptors, 6000),
        15 => (Circle, 2000),
        26 => (Walk(27), 3001),
        30 => (Ritual, 1000),
        _ => (Walk(point + 1), 1),
    }
}

fn walk(ctx: &ReducerContext, actor: &WorldEntity, naralex: u64, point: u8) -> (NaralexStep, u64) {
    let guid = actor.guid;
    let to = PATH[point as usize];
    let spline = ctx.db.game_creature_spline().guid().find(guid);
    let now = time::now_micros(ctx);
    if actor.in_combat()
        || eventai::movement::returning_home(ctx, guid)
        || world::leg_in_flight(actor, spline.as_ref(), now)
    {
        return (Walk(point), 500);
    }
    let at = world::position_on_leg(actor, spline.as_ref(), now);
    if (at.x - to.0).hypot(at.y - to.1) > 0.5 {
        let leg = ScriptedMove {
            to,
            run: false,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        };
        if let Err(error) = leg.start(ctx, guid) {
            spacetimedb::log::warn!("Naralex waypoint {point}: {error}");
        }
        let delay = ctx
            .db
            .game_creature_spline()
            .guid()
            .find(guid)
            .map_or(500, |s| u64::from(s.dur_ms).max(1));
        return (Walk(point), delay);
    }
    movement(
        ctx,
        guid,
        MovementOperation::SetHome(eventai::HomePosition::Current),
    );
    match point {
        0 => speak(ctx, guid, 1255),
        7 => speak(ctx, guid, 1256),
        26 => {
            let _ = eventai::movement::apply_relay_orientation(ctx, guid, 6.24);
            speak(ctx, guid, 1263);
        }
        30 => {
            let _ = eventai::movement::apply_relay_facing(ctx, guid, Some(naralex));
            upsert_state_row(
                ctx,
                actor.instance_id,
                DISCIPLE,
                crate::encounter::ENCOUNTER_IN_PROGRESS,
                1,
            );
            casting(ctx, guid, true);
        }
        _ => {}
    }
    reached(point)
}

fn after(step: NaralexStep, ready: bool) -> (NaralexStep, u64) {
    match step {
        Mark => (Walk(1), 1),
        Raptors => (WaitRaptors, 2000),
        WaitRaptors if ready => (Walk(8), 5000),
        WaitRaptors => (WaitRaptors, 1000),
        Circle => (Cleanse, 2000),
        Cleanse => (Vipers, 15000),
        Vipers => (WaitCast, 1000),
        WaitCast if ready => (WaitCombat, 1000),
        WaitCast => (WaitCast, 1000),
        WaitCombat if ready => (Walk(16), 2000),
        WaitCombat => (WaitCombat, 2000),
        Ritual => (Awakening, 2000),
        Awakening => (Stir, 4000),
        Stir => (Moccasins, 5000),
        Moccasins => (Ectoplasm, 40000),
        Ectoplasm => (Nightmare, 40000),
        Nightmare => (Mutanus, 10000),
        Mutanus => (Warn, 2000),
        Warn => (Wake, 2000),
        Wake if ready => (Thank, 2000),
        Wake => (Wake, 2000),
        Thank if ready => (Stand, 5000),
        Thank => (Thank, 2000),
        Stand => (Transform, 8000),
        Transform => (Fly(0), 8000),
        Walk(_) | Fly(_) => unreachable!(),
    }
}

fn fly(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    naralex: &WorldEntity,
    index: u8,
) -> Option<(NaralexStep, u64)> {
    let Some(&(x, y, z, nz, angle)) = EXIT.get(index as usize) else {
        for guid in [actor.guid, naralex.guid] {
            creatures::despawn_creature_entity(ctx, guid);
            let spawns = ctx.db.game_creature_spawn();
            if let Some(mut spawn) = spawns.guid().find(guid) {
                spawn.despawn_at = time::timer_never(ctx);
                spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(43_200_000_000);
                spawns.guid().update(spawn);
            }
        }
        return None;
    };
    let mut delay = 0;
    for (unit, height) in [(actor, z), (naralex, nz)] {
        let at = world::position(ctx, unit);
        let ms = ((at.x - x).hypot(at.y - y).hypot(at.z - height) * 1000. / 35.).ceil() as u32;
        if unit.guid == actor.guid {
            delay = u64::from(ms);
        }
        let course = leg::Course::straight((x, y, height), ms, true)
            .held_until_landed(true)
            .final_facing(Some(angle));
        if let Some(mover) = ctx.db.game_world_entity().guid().find(unit.guid) {
            leg::start(ctx, mover, course);
        }
    }
    Some((Fly(index + 1), delay))
}

fn advance(
    ctx: &ReducerContext,
    row: &mut NaralexEscort,
    actor: &WorldEntity,
    naralex: &WorldEntity,
) -> Option<(NaralexStep, u64)> {
    let guid = actor.guid;
    let other = naralex.guid;
    let ready = match row.step {
        Walk(point) => return Some(walk(ctx, actor, other, point)),
        Fly(index) => return fly(ctx, actor, naralex, index),
        WaitRaptors => row.summons.is_empty(),
        WaitCast => spell::pending_cast(ctx, guid).is_none(),
        WaitCombat => {
            !actor.in_combat()
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(row.starter)
                    .is_some_and(|u| u.instance_id == row.instance && !u.in_combat())
        }
        Wake => get_encounter_state(ctx, row.instance, MUTANUS) == ENCOUNTER_DONE,
        Thank => ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_none(),
        _ => true,
    };
    let next = after(row.step, ready);
    if !ready {
        return Some(next);
    }
    if let Some((entry, points)) = wave(row.step) {
        if row.step == Raptors {
            let _ = eventai::movement::apply_relay_orientation(ctx, guid, 5.86);
        }
        for &(x, y, z) in points {
            let location = SummonLocation {
                x,
                y,
                z,
                orientation: 0.,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            };
            match creatures::place_temporary_summon(ctx, actor, entry, location) {
                Ok(id) => row.summons.push(id),
                Err(error) => spacetimedb::log::warn!("Naralex summon {entry}: {error}"),
            }
        }
        return Some(next);
    }
    match row.step {
        Mark => {
            let at = world::position(ctx, actor);
            let range = 30. + bounding_radius(ctx, actor);
            for player in
                crate::helpers::entities_near(ctx, MAP, row.instance, at.x, at.y, range + 5.)
            {
                if player.is_player()
                    && !player.dead
                    && world::distance_sq(ctx, actor, &player)
                        < (range + bounding_radius(ctx, &player)).powi(2)
                {
                    cast(ctx, actor, 5232, player.guid);
                }
            }
        }
        WaitRaptors => speak(ctx, guid, 1257),
        Circle => speak(ctx, guid, 1258),
        Cleanse => {
            cast(ctx, actor, 6270, guid);
            casting(ctx, guid, true);
        }
        WaitCast => casting(ctx, guid, false),
        WaitCombat => speak(ctx, guid, 1259),
        Ritual => {
            let _ = eventai::movement::apply_relay_facing(ctx, guid, Some(other));
            speak(ctx, guid, 1264);
        }
        Awakening => {
            cast(ctx, actor, 6271, guid);
            speak(ctx, guid, 1265);
        }
        Stir => speak(ctx, other, 1268),
        Nightmare => {
            speak(ctx, other, 1269);
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                let _ = creatures::rest::play_emote(ctx, unit, 1, 0);
            }
        }
        Warn => {
            if let Some(boss) =
                living(ctx, naralex, 3654).filter(|u| world::distance_sq(ctx, u, naralex) <= 10000.)
            {
                if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                    dialogue::say_to(ctx, unit, 1276, boss.guid);
                }
            }
        }
        Wake => {
            let _ = apply_relay_stand_state(ctx, other, 1);
            speak(ctx, other, 1271);
            spell::interrupt_non_melee_spells(ctx, guid, 6271);
            spell::shed_auras(
                ctx,
                spell::auras_on(ctx, guid)
                    .filter(|a| a.spell_id == 6271)
                    .collect(),
            );
            upsert_state_row(ctx, row.instance, DISCIPLE, ENCOUNTER_DONE, 3);
        }
        Thank => {
            crate::combat::engage::script_combat_stop(ctx, actor);
            speak(ctx, guid, 1267);
        }
        Stand => {
            speak(ctx, other, 1272);
            let _ = apply_relay_stand_state(ctx, other, 0);
        }
        Transform => {
            speak(ctx, other, 2103);
            cast(ctx, actor, 8153, guid);
            cast(ctx, naralex, 8153, other);
            casting(ctx, guid, false);
        }
        _ => unreachable!(),
    }
    Some(next)
}

fn combat(ctx: &ReducerContext, row: &mut NaralexEscort, unit: &WorldEntity, now: u64) {
    let elapsed = now.saturating_sub(row.checked_ms);
    row.checked_ms = now;
    if now >= row.potion_ms {
        if u64::from(unit.health) * 5 < u64::from(unit.max_health) * 4 {
            cast(ctx, unit, 8141, unit.guid);
        }
        row.potion_ms = now + 45000;
    }
    if !unit.in_combat()
        || !matches!(
            row.step,
            Walk(_) | Mark | Raptors | WaitRaptors | Circle | Cleanse | WaitCombat
        )
        || ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(unit.guid)
            .is_none()
    {
        return;
    }
    row.sleep_left_ms = row.sleep_left_ms.saturating_sub(elapsed);
    if row.sleep_left_ms == 0 {
        let list = crate::threat::ranked(ctx, unit.guid);
        if list.len() > 1 {
            let target = list[1 + ctx.random::<u32>() as usize % (list.len() - 1)].0;
            cast(ctx, unit, 1090, target);
        }
        row.sleep_left_ms = 30000;
    }
}

#[reducer]
pub fn advance_naralex(ctx: &ReducerContext, row: NaralexEscort) {
    let rows = ctx.db.game_naralex_escort();
    if !time::scheduler_authorized(ctx)
        || !rows.scheduled_id().delete(row.scheduled_id)
        || !crate::instance::run_is_live(ctx, row.instance, MAP)
        || creatures::current_life_seq(ctx, row.actor) != row.life
    {
        return;
    }
    let mut row = row;
    let entities = ctx.db.game_world_entity();
    let live = |guid: u64, entry: u32| {
        entities.guid().find(guid).filter(|u| {
            !u.dead && u.instance_id == row.instance && u.map_id == MAP && u.entry == entry
        })
    };
    let (Some(actor), Some(naralex)) = (live(row.actor, 3678), live(row.naralex, 3679)) else {
        return;
    };
    let now = time::now_ms(ctx);
    direct_attackers(ctx, &actor, &mut row);
    if now >= row.due_ms {
        let Some((step, delay)) = advance(ctx, &mut row, &actor, &naralex) else {
            return;
        };
        row.step = step;
        row.due_ms = now + delay;
    }
    combat(ctx, &mut row, &actor, now);
    let delay = (row.due_ms - now).clamp(1, if row.summons.is_empty() { 1000 } else { 500 });
    row.scheduled_id = 0;
    row.scheduled_at = schedule(ctx, delay);
    rows.insert(row);
}

#[test]
fn disciple_waits_for_raptors_then_for_the_cast_and_starter() {
    assert_eq!(reached(0), (Mark, 5000));
    assert_eq!(reached(7), (Raptors, 6000));
    assert_eq!(wave(Raptors).unwrap().1.len(), 2);
    assert_eq!(after(WaitRaptors, false), (WaitRaptors, 1000));
    assert_eq!(after(WaitRaptors, true), (Walk(8), 5000));
    assert_eq!(reached(15), (Circle, 2000));
    assert_eq!(after(Cleanse, true), (Vipers, 15000));
    assert_eq!(wave(Vipers).unwrap().1.len(), 3);
    assert_eq!(after(WaitCast, false), (WaitCast, 1000));
    assert_eq!(after(WaitCast, true), (WaitCombat, 1000));
    assert_eq!(after(WaitCombat, false), (WaitCombat, 2000));
    assert_eq!(after(WaitCombat, true), (Walk(16), 2000));
    assert_eq!(reached(26), (Walk(27), 3001));
}

#[test]
fn naralex_waves_overlap_until_mutanus_dies_then_both_druids_leave() {
    let (mut step, mut elapsed) = reached(30);
    let mut waves = Vec::new();
    while step != Wake {
        if let Some((entry, points)) = wave(step) {
            waves.push((elapsed, entry, points.len()));
        }
        let (next, delay) = after(step, false);
        elapsed += delay;
        step = next;
    }
    assert_eq!(
        waves,
        [(12000, 5762, 3), (52000, 5763, 7), (102000, 3654, 1)]
    );
    assert_eq!(after(Wake, false), (Wake, 2000));
    assert_eq!(after(Wake, true), (Thank, 2000));
    assert_eq!(after(Thank, false), (Thank, 2000));
    assert_eq!(after(Thank, true), (Stand, 5000));
    assert_eq!(after(Stand, true), (Transform, 8000));
    assert_eq!(after(Transform, true), (Fly(0), 8000));
    assert_eq!(EXIT.len(), 6);
}
