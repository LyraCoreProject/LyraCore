//! vMaNGOS razorfen_kraul.cpp and razorfen_downs.cpp, with ScriptedEscortAI's
//! party leash. Interrupted walks retry the same destination, so combat cannot
//! skip a waypoint or repeat its effects.
pub(crate) mod gopher;

use super::*;
use crate::creatures::{
    eventai::{self, mobility::SummonDespawn},
    leg::ScriptedMove,
    place_temporary_summon,
    presentation::apply_relay_npc_flags,
    tick::game_creature_spline,
    SummonLocation,
};
use crate::game_melee_attack;
use crate::spell::{CastRequest, CreatureSpellCasterAdmission};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, TimeDuration};

const WILLIX: u32 = 4508;
const BELNISTRASZ: u32 = 8516;
const SHUTDOWN: u32 = 12774;
const QUESTGIVER: u32 = 2;
const IMMUNE_TO_NPC: u32 = 0x200;
type Point = (f32, f32, f32);

// script_waypoint, through the pause at Willix 45 and the idol at Belnistrasz
// 24. Point 25 repeats the idol position with no wait before disappearing.
const KRAUL: &[(Point, u32)] = &[
    ((2194.38, 1791.65, 65.48), 5000),
    ((2188.56, 1805.87, 64.45), 0),
    ((2186.2, 1836.28, 59.859), 5000),
    ((2163.27, 1851.67, 56.73), 0),
    ((2140.22, 1845.02, 48.32), 0),
    ((2131.5, 1804.29, 46.85), 0),
    ((2096.18, 1789.03, 51.13), 3000),
    ((2074.46, 1780.09, 55.64), 0),
    ((2055.12, 1768.67, 58.46), 0),
    ((2037.83, 1748.62, 60.27), 5000),
    ((2037.51, 1728.94, 60.85), 0),
    ((2044.7, 1711.71, 59.71), 0),
    ((2067.66, 1701.84, 57.77), 0),
    ((2078.91, 1704.54, 56.77), 0),
    ((2097.65, 1715.24, 54.74), 3000),
    ((2106.44, 1720.98, 54.41), 0),
    ((2123.96, 1732.56, 52.27), 0),
    ((2153.82, 1728.73, 51.92), 0),
    ((2163.49, 1706.33, 54.42), 0),
    ((2158.75, 1695.98, 55.7), 0),
    ((2142.6, 1680.72, 58.24), 0),
    ((2118.31, 1671.54, 59.21), 0),
    ((2086.02, 1672.04, 61.24), 0),
    ((2068.81, 1658.93, 61.24), 0),
    ((2062.82, 1633.31, 64.35), 0),
    ((2060.92, 1600.11, 62.41), 3000),
    ((2063.05, 1589.16, 63.26), 0),
    ((2063.67, 1577.22, 65.89), 0),
    ((2057.94, 1560.68, 68.4), 0),
    ((2052.56, 1548.05, 73.35), 0),
    ((2045.22, 1543.4, 76.65), 0),
    ((2034.35, 1543.01, 79.7), 0),
    ((2029.95, 1542.94, 80.79), 0),
    ((2021.34, 1538.67, 80.8), 0),
    ((2012.45, 1549.48, 79.93), 0),
    ((2008.05, 1554.92, 80.44), 0),
    ((2006.54, 1562.72, 81.11), 0),
    ((2003.8, 1576.43, 81.57), 0),
    ((2000.57, 1590.06, 80.62), 0),
    ((1998.96, 1596.87, 80.22), 0),
    ((1991.19, 1600.82, 79.39), 0),
    ((1980.71, 1601.44, 79.77), 0),
    ((1967.22, 1600.18, 80.62), 0),
    ((1956.43, 1596.97, 81.75), 0),
    ((1954.87, 1592.02, 82.18), 3000),
    ((1948.35, 1571.35, 80.96), 30000),
];
const DOWNS: &[(Point, u32)] = &[
    ((2603.18, 725.259, 54.6927), 0),
    ((2587.13, 734.392, 55.231), 0),
    ((2570.69, 753.572, 54.5855), 0),
    ((2558.51, 747.66, 54.4482), 0),
    ((2544.23, 772.924, 47.9255), 0),
    ((2530.08, 797.475, 45.97), 0),
    ((2521.83, 799.127, 44.3061), 0),
    ((2502.61, 789.222, 39.5074), 0),
    ((2495.25, 789.406, 39.499), 0),
    ((2488.07, 802.455, 42.9834), 0),
    ((2486.64, 826.649, 43.6363), 0),
    ((2492.64, 835.166, 45.1427), 0),
    ((2505.02, 847.564, 47.6487), 0),
    ((2538.96, 877.362, 47.6781), 0),
    ((2546.07, 885.672, 47.6789), 0),
    ((2548.02, 897.584, 47.7277), 0),
    ((2544.29, 909.116, 46.2506), 0),
    ((2523.6, 920.306, 45.8717), 0),
    ((2522.69, 933.546, 47.5769), 0),
    ((2531.63, 959.893, 49.4111), 0),
    ((2540.23, 973.338, 50.1241), 0),
    ((2547.21, 977.489, 49.9759), 0),
    ((2558.75, 969.243, 50.7353), 0),
    ((2575.6, 950.138, 52.846), 0),
];

#[derive(SpacetimeType, Clone, Copy, PartialEq, Eq, Debug)]
pub enum EscortStep {
    Walk(u8),
    Ritual(u8),
    TurnIn,
}

#[table(accessor = game_razorfen_escort, scheduled(advance_razorfen))]
pub struct RazorfenEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub quest: u32,
    pub step: EscortStep,
    pub due_ms: u64,
    pub warned: bool,
}

crate::outside_table_catalog!(game_razorfen_escort);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_razorfen_escort().instance().delete(instance);
    ctx.db.game_belnistrasz_combat().instance().delete(instance);
    gopher::clear(ctx, instance);
}

pub(super) fn respawn(ctx: &ReducerContext, unit: &WorldEntity) {
    let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(super) fn died(ctx: &ReducerContext, guid: u64) {
    stop_casting(ctx, guid);
    let escorts = ctx.db.game_razorfen_escort();
    if let Some(row) = escorts.actor().find(guid) {
        escorts.actor().delete(guid);
        crate::quest::fail_script_group(ctx, row.player, row.quest);
    }
}

fn start(map: u32, entry: u32, quest: u32) -> Option<(u8, u32, u32)> {
    match (map, entry, quest) {
        (47, WILLIX, 1144) => Some((0, 113, 1482)),
        (129, BELNISTRASZ, 3525) => Some((1, 250, 4493)),
        _ => None,
    }
}

pub(crate) fn accept(ctx: &ReducerContext, actor: u64, player: u64, quest: u32) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(actor) else {
        return;
    };
    let Some((point, faction, text)) = start(unit.map_id, unit.entry, quest) else {
        return;
    };
    let instance = unit.instance_id;
    if instance == 0
        || ctx
            .db
            .game_razorfen_escort()
            .instance()
            .find(instance)
            .is_some()
    {
        return;
    }
    let _ = apply_relay_faction(ctx, actor, faction, false);
    let _ = apply_relay_npc_flags(ctx, actor, u32::MAX, RelayFlagOperation::Remove);
    if unit.entry == WILLIX {
        let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    }
    dialogue::say_to(ctx, unit, text, player);
    let now = crate::time::now(ctx);
    ctx.db.game_razorfen_escort().insert(RazorfenEscort {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, now + TimeDuration::from_micros(1_000_000)),
        instance,
        actor,
        life: crate::creatures::current_life_seq(ctx, actor),
        player,
        quest,
        step: EscortStep::Walk(point),
        due_ms: crate::time::now_ms(ctx) + 2500,
        warned: false,
    });
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    let text = match (unit.map_id, unit.entry) {
        (47, WILLIX) => {
            let Some(&text) = [1546, 1544, 1545, 1547].get((ctx.random::<u32>() % 7) as usize)
            else {
                return;
            };
            text
        }
        (129, BELNISTRASZ) => {
            let escorts = ctx.db.game_razorfen_escort();
            let Some(mut row) = escorts
                .actor()
                .find(unit.guid)
                .filter(|r| matches!(r.step, EscortStep::Ritual(_)))
            else {
                start_casting(ctx, unit);
                return;
            };
            if row.warned {
                return;
            }
            row.warned = true;
            escorts.scheduled_id().update(row);
            9007 + ctx.random::<u32>() % 2
        }
        _ => return,
    };
    if let Some(actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
        dialogue::say_to(ctx, actor, text, target);
    }
}

// UpdateEscortAI resets both clocks on evade, and rearms each attempt
// independently even if the other spell is already being cast.
#[table(accessor = game_belnistrasz_combat, scheduled(cast_belnistrasz))]
pub struct BelnistraszCombat {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    #[unique]
    pub instance: u64,
    pub life: u64,
    pub fireball_ms: u64,
    pub nova_ms: u64,
}

crate::outside_table_catalog!(game_belnistrasz_combat);

pub(crate) fn stop_casting(ctx: &ReducerContext, actor: u64) {
    ctx.db.game_belnistrasz_combat().actor().delete(actor);
}

fn start_casting(ctx: &ReducerContext, unit: &WorldEntity) {
    let timers = ctx.db.game_belnistrasz_combat();
    if timers.instance().find(unit.instance_id).is_some() {
        return;
    }
    let now = crate::time::now_ms(ctx);
    timers.insert(BelnistraszCombat {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(
            ctx,
            crate::time::now(ctx) + TimeDuration::from_micros(1_000_000),
        ),
        actor: unit.guid,
        instance: unit.instance_id,
        life: crate::creatures::current_life_seq(ctx, unit.guid),
        fireball_ms: now + 1000,
        nova_ms: now + 6000,
    });
}

fn rotation(
    now: u64,
    fireball: &mut u64,
    nova: &mut u64,
    mut attempt: impl FnMut(u32) -> u32,
) -> u64 {
    if now >= *fireball {
        *fireball = now + 2000 + u64::from(attempt(9053) % 1001);
    }
    if now >= *nova {
        *nova = now + 10000 + u64::from(attempt(11831) % 5001);
    }
    (*fireball).min(*nova) - now
}

#[reducer]
pub fn cast_belnistrasz(ctx: &ReducerContext, row: BelnistraszCombat) {
    let mut row = row;
    let timers = ctx.db.game_belnistrasz_combat();
    if !crate::time::scheduler_authorized(ctx) || !timers.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|u| {
            !u.dead
                && u.map_id == 129
                && u.entry == BELNISTRASZ
                && u.instance_id == row.instance
                && crate::creatures::current_life_seq(ctx, u.guid) == row.life
                && crate::instance::run_is_live(ctx, row.instance, u.map_id)
        })
    else {
        return;
    };
    let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(unit.guid) else {
        return;
    };
    let delay = rotation(
        crate::time::now_ms(ctx),
        &mut row.fireball_ms,
        &mut row.nova_ms,
        |spell| {
            let request = CastRequest::new(unit.guid, spell, unit.level as u8, attack.target_guid);
            let _ = crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
            ctx.random()
        },
    );
    row.scheduled_id = 0;
    row.scheduled_at = crate::time::schedule_time(
        ctx,
        crate::time::now(ctx) + TimeDuration::from_micros(delay as i64 * 1000),
    );
    timers.insert(row);
}

#[test]
fn belnistrasz_rearms_both_attempts_in_fireball_first_order() {
    let (mut fire, mut nova) = (1000, 6000);
    let mut spells = Vec::new();
    let mut attempt = |spell| {
        spells.push(spell);
        if spell == 9053 {
            1000
        } else {
            5000
        }
    };
    assert_eq!(rotation(1000, &mut fire, &mut nova, &mut attempt), 3000);
    assert_eq!(rotation(4000, &mut fire, &mut nova, &mut attempt), 2000);
    assert_eq!(rotation(7000, &mut fire, &mut nova, &mut attempt), 3000);
    assert_eq!(spells, [9053, 9053, 9053, 11831]);
    assert_eq!((fire, nova), (10000, 22000));
    assert_eq!(rotation(22000, &mut fire, &mut nova, |_| 0), 2000);
    assert_eq!((fire, nova), (24000, 32000));
}

fn willix(point: u8) -> Option<(u32, &'static [Point])> {
    Some(match point {
        2 => (1483, &[]),
        6 => (1484, &[]),
        9 => (1485, &[]),
        14 => (
            1486,
            &[(2151.42, 1733.18, 52.1), (2144.463, 1726.89, 51.93)],
        ),
        25 => (1487, &[]),
        33 => (1488, &[]),
        44 => (
            1490,
            &[(1956.433, 1597.97, 81.75), (1958.971, 1599.01, 81.44)],
        ),
        45 => (1493, &[]),
        _ => return None,
    })
}

fn say(ctx: &ReducerContext, guid: u64, text: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        dialogue::say(ctx, unit, text);
    }
}

fn after_stop(entry: u32, point: u8, wait: u32) -> (EscortStep, u64) {
    match (entry, point) {
        (WILLIX, 45) => (EscortStep::TurnIn, 0),
        (BELNISTRASZ, 24) => (EscortStep::Ritual(0), 1000),
        _ => (EscortStep::Walk(point + 1), u64::from(wait) + 1),
    }
}

fn reached(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut RazorfenEscort,
    point: u8,
    wait: u32,
) {
    let now = crate::time::now_ms(ctx);
    // Resume from the last waypoint after evading.
    eventai::movement::apply(
        ctx,
        unit.guid,
        eventai::current_definition_revision(ctx, unit.guid),
        eventai::MovementOperation::SetHome(eventai::HomePosition::Current),
    );
    let (step, delay) = after_stop(unit.entry, point, wait);
    row.step = step;
    row.due_ms = now + delay;
    if step == EscortStep::Ritual(0) {
        stop_casting(ctx, unit.guid);
        say(ctx, unit.guid, 4501);
        return;
    }
    if unit.entry == WILLIX {
        if let Some((line, boars)) = willix(point) {
            say(ctx, unit.guid, line);
            for &(x, y, z) in boars {
                let location = SummonLocation {
                    x,
                    y,
                    z,
                    orientation: 0.,
                    lifetime_ms: 25000,
                    despawn: SummonDespawn::TimedOutOfCombat,
                };
                match place_temporary_summon(ctx, unit, 4514, location) {
                    Ok(guid) => {
                        crate::combat::arm_creature_engagement(ctx, guid, unit.guid, true);
                    }
                    Err(error) => spacetimedb::log::warn!("Willix ambush: {error}"),
                }
            }
        }
        if step == EscortStep::TurnIn {
            let _ = apply_relay_npc_flags(ctx, unit.guid, QUESTGIVER, RelayFlagOperation::Add);
            crate::quest::group_event_happened(ctx, row.player, unit, row.quest);
        }
    }
}

fn walk(ctx: &ReducerContext, unit: &WorldEntity, row: &mut RazorfenEscort, point: u8) {
    let (to, wait) = if unit.entry == WILLIX {
        KRAUL[point as usize]
    } else {
        DOWNS[point as usize - 1]
    };
    let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    let now = crate::time::now_micros(ctx);
    if crate::world::leg_in_flight(unit, leg.as_ref(), now)
        || eventai::movement::returning_home(ctx, unit.guid)
    {
        return;
    }
    let at = crate::world::position_on_leg(unit, leg.as_ref(), now);
    // Match the endpoint tolerance used by leg::route_to.
    if (at.x - to.0).hypot(at.y - to.1) <= 0.5 {
        reached(ctx, unit, row, point, wait);
        return;
    }
    let movement = ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    };
    if let Err(error) = movement.start(ctx, unit.guid) {
        spacetimedb::log::warn!("Razorfen escort waypoint {point}: {error}");
    } else if let Some(leg) = ctx.db.game_creature_spline().guid().find(unit.guid) {
        row.due_ms = leg.start_micros.div_ceil(1000) + u64::from(leg.dur_ms);
    }
}

fn party_in_range(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> bool {
    let entities = ctx.db.game_world_entity();
    if entities
        .guid()
        .find(player)
        .is_none_or(|owner| owner.instance_id != unit.instance_id)
    {
        return false;
    }
    // A temporarily unavailable group roster is not evidence of abandonment.
    crate::quest::script_group(ctx, player).is_none_or(|members| {
        members.into_iter().any(|guid| {
            entities.guid().find(guid).is_some_and(|member| {
                member.instance_id == unit.instance_id
                    && crate::world::distance_sq(ctx, &member, unit) <= 100. * 100.
            })
        })
    })
}

#[reducer]
pub fn advance_razorfen(ctx: &ReducerContext, row: RazorfenEscort) {
    let mut row = row;
    if !crate::time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_razorfen_escort()
            .scheduled_id()
            .delete(row.scheduled_id)
    {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(unit) = entities.guid().find(row.actor).filter(|unit| {
        !unit.dead
            && unit.instance_id == row.instance
            && start(unit.map_id, unit.entry, row.quest).is_some()
    }) else {
        return;
    };
    if crate::creatures::current_life_seq(ctx, row.actor) != row.life
        || !crate::instance::run_is_live(ctx, row.instance, unit.map_id)
    {
        return;
    }
    let now = crate::time::now_ms(ctx);
    if !unit.in_combat() && !party_in_range(ctx, &unit, row.player) {
        crate::quest::fail_script_group(ctx, row.player, row.quest);
        crate::creatures::despawn_creature_entity(ctx, row.actor);
        return;
    }
    if now >= row.due_ms {
        match row.step {
            EscortStep::Walk(point) if !unit.in_combat() => walk(ctx, &unit, &mut row, point),
            EscortStep::Ritual(phase) => {
                if phase as usize == RITUAL.len() {
                    finish(ctx, &unit, &row);
                    return;
                }
                ritual(ctx, &unit, phase);
                row.step = EscortStep::Ritual(phase + 1);
                row.due_ms = now + RITUAL[phase as usize].0;
            }
            _ => {}
        }
    }
    let delay = if row.due_ms > now {
        (row.due_ms - now).min(1000)
    } else {
        1000
    };
    row.scheduled_id = 0;
    row.scheduled_at = crate::time::schedule_time(
        ctx,
        crate::time::now(ctx) + TimeDuration::from_micros(delay as i64 * 1000),
    );
    ctx.db.game_razorfen_escort().insert(row);
}

// Delay after phase, optional warning, and summons made by the idol room spawner.
const PACK: &[u32] = &[7333, 7333, 7329, 7335];
const RITUAL: &[(u64, Option<u32>, &[u32])] = &[
    (1000, None, &[]),
    (39000, None, PACK),
    (20000, None, PACK),
    (20000, Some(4504), &[]),
    (40000, None, PACK),
    (40000, Some(4505), PACK),
    (20000, None, PACK),
    (40000, Some(4506), &[]),
    (20000, None, &[7356]),
    (3000, Some(4507), &[]),
];

fn ritual(ctx: &ReducerContext, unit: &WorldEntity, phase: u8) {
    if phase == 0 {
        eventai::movement::apply(
            ctx,
            unit.guid,
            eventai::current_definition_revision(ctx, unit.guid),
            eventai::MovementOperation::SetCombatMovement(eventai::MovementSwitch {
                enabled: false,
            }),
        );
        let _ = eventai::mobility::set_react_state(
            ctx,
            unit.guid,
            crate::creatures::CreatureReactState::Passive,
        );
        let request = CastRequest::new(unit.guid, SHUTDOWN, unit.level as u8, unit.guid);
        if let Err(error) =
            crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living)
        {
            spacetimedb::log::warn!("Idol Shutdown: {error:?}");
        }
    }
    let (_, line, entries) = RITUAL[phase as usize];
    if !entries.is_empty() {
        if let Err(error) = wave(ctx, unit, entries) {
            spacetimedb::log::warn!("Idol defense: {error}");
        }
    }
    if let Some(line) = line {
        say(ctx, unit.guid, line);
    }
}

fn wave(ctx: &ReducerContext, unit: &WorldEntity, entries: &[u32]) -> Result<(), String> {
    let (x, y, z, orientation) = [
        (2582.79, 954.392, 52.4821, 3.78736),
        (2569.42, 956.38, 52.2732, 5.42797),
        (2570.62, 942.393, 53.7433, 0.71558),
    ][(ctx.random::<u32>() % 3) as usize];
    let guid = place_temporary_summon(
        ctx,
        unit,
        8611,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 10000,
            despawn: SummonDespawn::TimedCombatOrDead,
        },
    )?;
    let Some(spawner) = ctx.db.game_world_entity().guid().find(guid) else {
        return Ok(());
    };
    for &entry in entries {
        let (dx, dy, facing) = if entry == 7356 {
            (0., 0., orientation)
        } else {
            let angle = ctx.random::<f32>() * std::f32::consts::TAU;
            (2. * angle.cos(), 2. * angle.sin(), 0.)
        };
        place_temporary_summon(
            ctx,
            &spawner,
            entry,
            SummonLocation {
                x: x + dx,
                y: y + dy,
                z,
                orientation: facing,
                lifetime_ms: 60000,
                despawn: SummonDespawn::TimedOrDead,
            },
        )?;
    }
    Ok(())
}

fn finish(ctx: &ReducerContext, unit: &WorldEntity, row: &RazorfenEscort) {
    crate::quest::group_event_happened(ctx, row.player, unit, row.quest);
    crate::spell::shed_auras(
        ctx,
        crate::spell::auras_on(ctx, unit.guid)
            .filter(|aura| aura.spell_id == SHUTDOWN)
            .collect(),
    );
    let brazier = ObjectSummon {
        entry: 152097,
        seconds: 3600,
        x_bits: 2577.196f32.to_bits(),
        y_bits: 947.0781f32.to_bits(),
        z_bits: 53.16757f32.to_bits(),
        orientation_bits: 2.356195f32.to_bits(),
    };
    let at = crate::world::position(ctx, unit);
    if let Err(error) = brazier.place_at(
        ctx,
        (unit.map_id, row.instance),
        at,
        0,
        [0., 0., 0.9238796, 0.3826832],
    ) {
        spacetimedb::log::warn!("Belnistrasz brazier: {error}");
    }
    for entry in [151951u32, 151973, 151952] {
        let fires =
            ctx.db
                .game_gameobject()
                .by_template_scope()
                .filter((entry, unit.map_id, row.instance));
        for fire in fires {
            if entry == 151952
                || (fire.x - at.x).powi(2) + (fire.y - at.y).powi(2) + (fire.z - at.z).powi(2)
                    <= 2500.
            {
                crate::gameobject::deactivate_from_script(ctx, fire, 5400);
            }
        }
    }
    crate::creatures::despawn_creature_entity(ctx, unit.guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn willix_ambushes_precede_the_questgiver_stop() {
        assert_eq!(start(47, 4508, 1144), Some((0, 113, 1482)));
        assert_eq!(start(129, 4508, 1144), None);
        assert_eq!(start(47, 4508, 3525), None);
        let ambushes: Vec<_> = (0..KRAUL.len() as u8)
            .filter_map(|point| {
                let (_, boars) = willix(point)?;
                (!boars.is_empty()).then_some((point, boars.len(), KRAUL[point as usize].1))
            })
            .collect();
        assert_eq!(ambushes, [(14, 2, 3000), (44, 2, 3000)]);
        assert_eq!(KRAUL.last().unwrap().0, (1948.35, 1571.35, 80.96));
        assert_eq!(willix(45), Some((1493, &[][..])));
        assert_eq!(willix(46), None);
        assert_eq!(after_stop(WILLIX, 44, 3000), (EscortStep::Walk(45), 3001));
        assert_eq!(after_stop(WILLIX, 45, 30000), (EscortStep::TurnIn, 0));
    }

    #[test]
    fn belnistrasz_defends_the_idol_through_plaguemaw_and_the_final_warning() {
        assert_eq!(start(129, 8516, 3525), Some((1, 250, 4493)));
        assert_eq!(start(47, 8516, 3525), None);
        assert_eq!(DOWNS.len(), 24);
        assert_eq!(DOWNS[23].0, (2575.6, 950.138, 52.846));
        let (step, mut elapsed) = after_stop(BELNISTRASZ, 24, 0);
        assert_eq!(step, EscortStep::Ritual(0));
        let mut waves = Vec::new();
        let mut lines = Vec::new();
        for &(delay, line, entries) in RITUAL {
            if !entries.is_empty() {
                waves.push((elapsed, entries));
            }
            if let Some(text) = line {
                lines.push((elapsed, text));
            }
            elapsed += delay;
        }
        assert_eq!(PACK, [7333, 7333, 7329, 7335]);
        assert_eq!(
            waves,
            [
                (2000, PACK),
                (41000, PACK),
                (81000, PACK),
                (121000, PACK),
                (161000, PACK),
                (221000, &[7356][..])
            ]
        );
        assert_eq!(
            lines,
            [
                (61000, 4504),
                (121000, 4505),
                (181000, 4506),
                (241000, 4507)
            ]
        );
        assert_eq!(elapsed, 244000);
    }
}
