//! Felwood.cpp's Ancient Spirit and Rescue From Jaedenar escorts.
//! The actor keeps its GUID across Arko'narin's change of template.
use super::{
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        movement, RelayFlagOperation,
    },
    leg::ScriptedMove,
    place_temporary_summon, presentation,
    tick::game_creature_spline,
    SummonLocation,
};
use crate::{
    encounter::dungeons::dialogue,
    game_creature_spawn, game_gameobject, game_melee_attack, game_world_entity, quest,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    time, WorldEntity,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration};

const AREI: u32 = 9598;
const CAPTURED: u32 = 11016;
const ARMED: u32 = 11018;
const TREY: u32 = 11141;
const ANCIENT_SPIRIT: u32 = 4261;
const RESCUE: u32 = 5203;

#[derive(SpacetimeType, Debug, PartialEq)]
pub enum FelwoodStep {
    Walk(u8),
    Ambush(Vec<u64>),
    Dialogue(u8),
    Leave,
}

#[table(accessor = game_felwood_escort, scheduled(advance_felwood_escort))]
pub struct FelwoodEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub quest: u32,
    pub step: FelwoodStep,
    pub due_ms: u64,
    pub trey: u64,
    pub warned_irontree: bool,
    pub warned_horror: bool,
    pub strike_ms: u64,
    pub cleave_ms: u64,
}
crate::outside_table_catalog!(game_felwood_escort);

fn starts(entry: u32, quest: u32) -> bool {
    matches!((entry, quest), (AREI, ANCIENT_SPIRIT) | (CAPTURED, RESCUE))
}

pub(crate) fn accept(ctx: &ReducerContext, actor: u64, player: u64, quest: u32) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor)
        .filter(|u| u.map_id == 1 && !u.dead && starts(u.entry, quest))
    else {
        return;
    };
    let escorts = ctx.db.game_felwood_escort();
    let life = super::current_life_seq(ctx, actor);
    if let Some(old) = escorts.actor().find(actor) {
        if old.life == life {
            return;
        }
        escorts.actor().delete(actor);
    }
    let _ = presentation::apply_relay_npc_flags(ctx, actor, u32::MAX, RelayFlagOperation::Remove);
    if unit.entry == AREI {
        let _ = presentation::apply_relay_faction(ctx, actor, 10, false);
        dialogue::say_to(ctx, unit, 5004, player);
    } else {
        let _ = presentation::apply_relay_stand_state(ctx, actor, 0);
        remove_immunity(ctx, actor);
        use_object(ctx, &unit, 176306);
    }
    escorts.insert(FelwoodEscort {
        scheduled_id: 0,
        scheduled_at: after(ctx, 1000),
        actor,
        life,
        player,
        quest,
        step: FelwoodStep::Walk(0),
        due_ms: time::now_ms(ctx) + 2500,
        trey: 0,
        warned_irontree: false,
        warned_horror: false,
        strike_ms: 0,
        cleave_ms: 0,
    });
}

pub(crate) fn respawn(ctx: &ReducerContext, actor: u64) {
    let _ =
        presentation::apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

fn remove_immunity(ctx: &ReducerContext, actor: u64) {
    let _ =
        presentation::apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
}

fn use_object(ctx: &ReducerContext, unit: &WorldEntity, entry: u32) {
    let at = crate::world::position(ctx, unit);
    if let Some(go) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, unit.map_id, unit.instance_id))
        .find(|go| (at.x - go.x).hypot(at.y - go.y).hypot(at.z - go.z) <= 5.)
    {
        let _ = crate::gameobject::activate_from_relay(ctx, unit.guid, go.guid);
    }
}

pub(crate) fn died(ctx: &ReducerContext, entry: u32, actor: u64) {
    if !matches!(entry, AREI | CAPTURED | ARMED) {
        return;
    }
    let escorts = ctx.db.game_felwood_escort();
    if let Some(row) = escorts.actor().find(actor) {
        escorts.actor().delete(actor);
        if super::current_life_seq(ctx, actor) == row.life {
            quest::fail_script_group(ctx, row.player, row.quest);
        }
    }
}

fn ambusher_died(step: &mut FelwoodStep, guid: u64) -> bool {
    let FelwoodStep::Ambush(alive) = step else {
        return false;
    };
    let Some(index) = alive.iter().position(|&id| id == guid) else {
        return false;
    };
    alive.swap_remove(index);
    if alive.is_empty() {
        *step = FelwoodStep::Dialogue(1);
    }
    true
}

pub(crate) fn irontree_died(ctx: &ReducerContext, actor: u64, guid: u64) {
    let escorts = ctx.db.game_felwood_escort();
    if let Some(mut row) = escorts.actor().find(actor) {
        if ambusher_died(&mut row.step, guid) {
            if row.step == FelwoodStep::Dialogue(1) {
                row.due_ms = time::now_ms(ctx) + 4000;
            }
            escorts.scheduled_id().update(row);
        }
    }
}

fn after(ctx: &ReducerContext, ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(ms as i64 * 1000),
    )
}

fn leave(ctx: &ReducerContext, actor: u64) {
    super::despawn_creature_entity(ctx, actor);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(actor) {
        let (_, secs) = spawn.respawn_delays(ctx.random(), ctx.random());
        spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(i64::from(secs) * 1_000_000);
        spawn.despawn_at = time::timer_never(ctx);
        spawns.guid().update(spawn);
    }
}

/// npc_cursed_ooze and npc_tainted_ooze SpellHit: the matching Filling Empty Jar despawns the
/// ooze, which then respawns on its spawn's delay.
fn jar_despawns(entry: u32, spell_id: u32) -> bool {
    matches!((entry, spell_id), (7086, 15698) | (7092, 15699))
}

pub(crate) fn ooze_hit(ctx: &ReducerContext, target: &WorldEntity, spell_id: u32) {
    if !target.is_player() && target.map_id == 1 && jar_despawns(target.entry, spell_id) {
        leave(ctx, target.guid);
    }
}

fn in_range(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> bool {
    let entities = ctx.db.game_world_entity();
    if entities
        .guid()
        .find(player)
        .is_none_or(|p| p.map_id != unit.map_id || p.instance_id != unit.instance_id)
    {
        return false;
    }
    quest::script_group(ctx, player).is_none_or(|members| {
        members.into_iter().any(|guid| {
            entities.guid().find(guid).is_some_and(|p| {
                p.map_id == unit.map_id
                    && p.instance_id == unit.instance_id
                    && crate::world::distance_sq(ctx, &p, unit) <= 100. * 100.
            })
        })
    })
}

#[reducer]
pub fn advance_felwood_escort(ctx: &ReducerContext, row: FelwoodEscort) {
    let escorts = ctx.db.game_felwood_escort();
    if !time::scheduler_authorized(ctx) || !escorts.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let mut row = row;
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|u| {
            !u.dead
                && u.map_id == 1
                && (starts(u.entry, row.quest) || (u.entry == ARMED && row.quest == RESCUE))
        })
    else {
        return;
    };
    if super::current_life_seq(ctx, row.actor) != row.life {
        return;
    }
    let now = time::now_ms(ctx);
    let attacks = ctx.db.game_melee_attack();
    let target = attacks
        .attacker_guid()
        .find(row.actor)
        .map(|a| a.target_guid);
    // AttackStart installs the attack before the first hit sets combat flags.
    let busy = unit.in_combat()
        || target.is_some()
        || attacks.by_target().filter(row.actor).next().is_some()
        || movement::returning_home(ctx, row.actor);
    if !busy && !in_range(ctx, &unit, row.player) {
        quest::fail_script_group(ctx, row.player, row.quest);
        leave(ctx, row.actor);
        return;
    }
    combat(ctx, &unit, &mut row, now, target);
    if now >= row.due_ms {
        match row.step {
            FelwoodStep::Walk(point) if !busy => walk(ctx, &unit, &mut row, point),
            FelwoodStep::Dialogue(phase) => arei_dialogue(ctx, &unit, &mut row, phase),
            FelwoodStep::Leave if !busy => return leave(ctx, row.actor),
            _ => {}
        }
    }
    let mut delay = if row.due_ms > now {
        (row.due_ms - now).min(1000)
    } else {
        1000
    };
    if target.is_some() && unit.entry != CAPTURED {
        let due = if unit.entry == AREI {
            row.strike_ms
        } else {
            row.strike_ms.min(row.cleave_ms)
        };
        delay = delay.min(due.saturating_sub(now).max(100));
    }
    row.scheduled_id = 0;
    row.scheduled_at = after(ctx, delay);
    escorts.insert(row);
}

fn cast(ctx: &ReducerContext, unit: &WorldEntity, spell: u32, target: u64) -> bool {
    let request = CastRequest::new(unit.guid, spell, unit.level as u8, target);
    spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok()
}

fn combat(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut FelwoodEscort,
    now: u64,
    target: Option<u64>,
) {
    let Some(target) = target else {
        row.strike_ms = 0;
        return;
    };

    if row.strike_ms == 0 {
        let enemy = ctx
            .db
            .game_world_entity()
            .guid()
            .find(target)
            .map(|u| u.entry);
        match (unit.entry, enemy) {
            (AREI, Some(7138 | 7139)) if !row.warned_irontree => {
                row.warned_irontree = true;
                dialogue::say_by_guid(ctx, unit.guid, 5474);
            }
            (AREI, Some(7132)) if !row.warned_horror => {
                row.warned_horror = true;
                say_to(ctx, unit.guid, 5005, row.player);
            }
            (AREI, _) => {}
            (_, Some(TREY)) => dialogue::say_by_guid(ctx, unit.guid, 6802),
            _ if ctx.random::<u32>().is_multiple_of(4) => say_to(ctx, unit.guid, 6801, target),
            _ => {}
        }
        row.strike_ms = now
            + if unit.entry == AREI {
                1000 + ctx.random::<u64>() % 3001
            } else {
                5000 + ctx.random::<u64>() % 2001
            };
        row.cleave_ms = now + 1000 + ctx.random::<u64>() % 3001;
    }
    rotation(
        unit.entry,
        now,
        &mut row.strike_ms,
        &mut row.cleave_ms,
        |spell| cast(ctx, unit, spell, target).then(|| ctx.random::<u64>() % 3001),
    );
}

// Both clocks retry refused casts. Only a successful cast rolls its next delay.
fn rotation(
    entry: u32,
    now: u64,
    strike_ms: &mut u64,
    cleave_ms: &mut u64,
    mut attempt: impl FnMut(u32) -> Option<u64>,
) {
    let (strike, delay) = match entry {
        AREI => (5337, 3000),
        ARMED => (16856, 7000),
        _ => return,
    };
    if now >= *strike_ms {
        if let Some(extra) = attempt(strike) {
            *strike_ms = now + delay + extra;
        }
    }
    if entry == ARMED && now >= *cleave_ms {
        if let Some(extra) = attempt(15496) {
            *cleave_ms = now + 3000 + extra;
        }
    }
}

fn say_to(ctx: &ReducerContext, actor: u64, text: u32, target: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(actor) {
        dialogue::say_to(ctx, unit, text, target)
    }
}

fn arei_dialogue(ctx: &ReducerContext, unit: &WorldEntity, row: &mut FelwoodEscort, phase: u8) {
    // The first line depends on Wither Strike succeeding, even after the ambush.
    let delay = match phase {
        1 => {
            if ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(unit.guid)
                .is_some_and(|a| cast(ctx, unit, 5337, a.target_guid))
            {
                say_to(ctx, unit.guid, 5023, row.player);
                3000
            } else {
                1
            }
        }
        2 => {
            dialogue::say_by_guid(ctx, unit.guid, 5026);
            7000
        }
        3 => {
            if cast(ctx, unit, 14888, unit.guid) {
                say_to(ctx, unit.guid, 5029, row.player)
            }
            5000
        }
        _ => {
            say_to(ctx, unit.guid, 5036, row.player);
            quest::group_event_happened(ctx, row.player, unit, row.quest);
            row.step = FelwoodStep::Leave;
            return;
        }
    };
    row.step = FelwoodStep::Dialogue(phase + 1);
    row.due_ms = time::now_ms(ctx) + delay;
}

type Point = (f32, f32, f32);

fn summon(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    entry: u32,
    (x, y, z): Point,
    orientation: f32,
) -> Option<u64> {
    let (lifetime_ms, despawn) = if unit.entry == AREI {
        (60000, SummonDespawn::TimedOutOfCombat)
    } else {
        (120000, SummonDespawn::TimedOrDead)
    };
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms,
        despawn,
    };
    match place_temporary_summon(ctx, unit, entry, location) {
        Ok(guid) => {
            if entry == TREY {
                dialogue::say_by_guid(ctx, guid, 6466)
            } else {
                if entry == 7139 {
                    say_to(ctx, unit.guid, 5473, guid)
                }
                crate::combat::arm_creature_engagement(ctx, guid, unit.guid, true);
            }
            Some(guid)
        }
        Err(error) => {
            spacetimedb::log::warn!("Felwood escort summon {entry}: {error}");
            None
        }
    }
}

fn reached(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut FelwoodEscort,
    point: u8,
    wait: u32,
) {
    let actor = unit.guid;
    movement::apply(
        ctx,
        actor,
        eventai::current_definition_revision(ctx, actor),
        eventai::MovementOperation::SetHome(eventai::HomePosition::Current),
    );
    row.due_ms = time::now_ms(ctx) + u64::from(wait) + 1;
    row.step = if point == 111 {
        FelwoodStep::Leave
    } else {
        FelwoodStep::Walk(point + 1)
    };
    if unit.entry == AREI {
        if point == 36 {
            let mut alive = Vec::new();
            for (entry, at) in [
                (7139, (6573.321, -1195.213, 442.489)),
                (7138, (6573.24, -1213.475, 443.643)),
                (7138, (6583.354, -1209.811, 444.769)),
            ] {
                if let Some(guid) = summon(ctx, unit, entry, at, 0.) {
                    alive.push(guid);
                }
            }
            if alive.is_empty() {
                row.step = FelwoodStep::Walk(point);
                return;
            }
            row.step = FelwoodStep::Ambush(alive);
            dialogue::say_by_guid(ctx, actor, 5008);
        }
        return;
    }
    match point {
        0 => say_to(ctx, actor, 6433, row.player),
        14 => dialogue::say_by_guid(ctx, actor, 6456),
        34 => dialogue::say_by_guid(ctx, actor, 6457),
        38 => {
            use_object(ctx, unit, 176225);
            if let Some(unit) = ctx.db.game_world_entity().guid().find(actor) {
                let _ = super::rest::play_emote(ctx, unit, 16, 0);
            }
        }
        39 => {
            cast(ctx, unit, 18163, actor);
        }
        40 => {
            let _ = movement::apply_relay_facing(ctx, actor, Some(row.player));
            dialogue::say_by_guid(ctx, actor, 6458);
            if let Err(error) = mobility::script_update_entry(ctx, actor, ARMED) {
                spacetimedb::log::warn!("Arko'narin equipment: {error}");
                row.step = FelwoodStep::Walk(point);
                return;
            }
            let _ = presentation::apply_relay_faction(ctx, actor, 250, false);
            remove_immunity(ctx, actor);
        }
        41 => {
            dialogue::say_by_guid(ctx, actor, 6460);
            for at in [
                (5082.068, -490.084, 296.856),
                (5084.135, -489.187, 296.832),
                (5085.676, -488.518, 296.824),
            ] {
                let _ = summon(ctx, unit, 9862, at, 5.15);
            }
        }
        104 => dialogue::say_by_guid(ctx, actor, 6461),
        105 => {
            row.trey =
                summon(ctx, unit, TREY, (4844.839, -395.763, 350.603), 6.25).unwrap_or_default()
        }
        106 => dialogue::say_by_guid(ctx, actor, 6463),
        107 => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(row.trey)
                .is_some_and(|u| {
                    !u.dead
                        && u.entry == TREY
                        && u.map_id == unit.map_id
                        && u.instance_id == unit.instance_id
                })
            {
                crate::combat::arm_creature_engagement(ctx, actor, row.trey, true);
            }
        }
        108 => {
            let _ = movement::apply_relay_facing(ctx, actor, Some(row.player));
            dialogue::say_by_guid(ctx, actor, 6468);
        }
        109 => quest::group_event_happened(ctx, row.player, unit, row.quest),
        _ => {}
    }
}

fn running(quest: u32, point: u8) -> bool {
    quest == RESCUE && matches!(point, 35..=43 | 110..=111)
}

fn walk(ctx: &ReducerContext, unit: &WorldEntity, row: &mut FelwoodEscort, point: u8) {
    let path = if row.quest == RESCUE {
        JAEDENAR
    } else {
        IRONTREE
    };
    let (to, wait) = path[point as usize];
    let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    let now = time::now_micros(ctx);
    if crate::world::leg_in_flight(unit, leg.as_ref(), now) {
        return;
    }
    let at = crate::world::position_on_leg(unit, leg.as_ref(), now);
    if (at.x - to.0).hypot(at.y - to.1) <= 0.5 {
        reached(ctx, unit, row, point, wait);
        return;
    }
    let movement = ScriptedMove {
        to,
        run: running(row.quest, point),
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    };
    if let Err(error) = movement.start(ctx, unit.guid) {
        spacetimedb::log::warn!("Felwood escort point {point}: {error}");
    } else if let Some(leg) = ctx.db.game_creature_spline().guid().find(unit.guid) {
        row.due_ms = leg.start_micros.div_ceil(1000) + u64::from(leg.dur_ms);
    }
}

// script_waypoint, indexed by pointid. Repeated positions carry separate actions.
const IRONTREE: &[(Point, u32)] = &[
    ((6004.27, -1180.49, 376.377), 0),
    ((6002.51, -1157.29, 381.407), 0),
    ((6029.23, -1139.72, 383.127), 0),
    ((6042.48, -1128.96, 386.582), 0),
    ((6062.82, -1115.52, 386.85), 0),
    ((6089.19, -1111.91, 383.105), 0),
    ((6104.39, -1114.56, 380.49), 0),
    ((6115.08, -1128.57, 375.779), 0),
    ((6119.35, -1147.31, 372.518), 0),
    ((6119.0, -1176.08, 371.072), 0),
    ((6120.98, -1198.41, 373.432), 0),
    ((6123.52, -1226.64, 374.119), 0),
    ((6127.74, -1246.04, 373.574), 0),
    ((6133.43, -1253.64, 369.1), 0),
    ((6150.79, -1269.15, 369.24), 0),
    ((6155.81, -1275.03, 373.627), 0),
    ((6163.54, -1307.13, 376.234), 0),
    ((6174.8, -1340.89, 379.039), 0),
    ((6191.14, -1371.26, 378.453), 0),
    ((6215.65, -1397.52, 376.012), 0),
    ((6243.78, -1407.68, 371.594), 0),
    ((6280.77, -1408.26, 370.554), 0),
    ((6325.36, -1406.69, 370.082), 0),
    ((6355.0, -1404.34, 370.646), 0),
    ((6374.68, -1399.18, 372.105), 0),
    ((6395.8, -1367.06, 374.91), 0),
    ((6408.57, -1333.49, 376.616), 0),
    ((6409.08, -1312.17, 379.598), 0),
    ((6418.69, -1277.7, 381.638), 0),
    ((6441.69, -1247.32, 387.246), 0),
    ((6462.14, -1226.32, 397.61), 0),
    ((6478.02, -1216.26, 408.284), 0),
    ((6499.63, -1217.09, 419.461), 0),
    ((6523.17, -1220.78, 430.549), 0),
    ((6542.72, -1217.0, 437.788), 0),
    ((6557.28, -1211.12, 441.452), 0),
    ((6574.57, -1204.59, 443.216), 19000),
];
const JAEDENAR: &[(Point, u32)] = &[
    ((5004.98, -440.237, 319.059), 4000),
    ((4992.22, -449.964, 317.057), 0),
    ((4988.55, -457.438, 316.289), 0),
    ((4989.98, -464.297, 316.846), 0),
    ((4994.04, -467.754, 318.055), 0),
    ((5002.31, -466.318, 319.965), 0),
    ((5011.8, -462.889, 321.501), 0),
    ((5020.53, -460.797, 321.97), 0),
    ((5026.84, -463.171, 321.345), 0),
    ((5028.66, -476.805, 318.726), 0),
    ((5029.5, -487.131, 318.179), 0),
    ((5031.18, -497.678, 316.533), 0),
    ((5032.72, -504.748, 314.744), 0),
    ((5035.0, -513.138, 314.372), 0),
    ((5037.49, -521.733, 313.221), 6000),
    ((5049.06, -519.546, 313.221), 0),
    ((5059.17, -522.93, 313.221), 0),
    ((5062.75, -529.933, 313.221), 0),
    ((5063.9, -538.827, 313.221), 0),
    ((5062.22, -545.635, 313.221), 0),
    ((5061.69, -552.333, 313.101), 0),
    ((5060.33, -560.349, 310.873), 0),
    ((5055.62, -565.541, 308.737), 0),
    ((5049.8, -567.604, 306.537), 0),
    ((5043.01, -564.946, 303.682), 0),
    ((5038.22, -559.823, 301.463), 0),
    ((5039.46, -548.675, 297.824), 0),
    ((5043.44, -538.807, 297.801), 0),
    ((5056.4, -528.954, 297.801), 0),
    ((5064.4, -521.904, 297.801), 0),
    ((5067.62, -512.999, 297.196), 0),
    ((5065.99, -505.329, 297.214), 0),
    ((5062.24, -499.086, 297.448), 0),
    ((5065.09, -492.069, 298.054), 0),
    ((5071.19, -491.173, 297.666), 5000),
    ((5087.47, -496.478, 296.677), 0),
    ((5095.55, -508.639, 296.677), 0),
    ((5104.3, -521.014, 296.677), 0),
    ((5110.13, -532.123, 296.677), 4000),
    ((5110.13, -532.123, 296.677), 4000),
    ((5110.13, -532.123, 296.677), 4000),
    ((5110.13, -532.123, 296.677), 0),
    ((5099.75, -510.823, 296.677), 0),
    ((5091.94, -497.516, 296.677), 0),
    ((5079.38, -486.811, 297.638), 0),
    ((5069.21, -488.77, 298.082), 0),
    ((5064.24, -496.051, 297.275), 0),
    ((5065.08, -505.239, 297.361), 0),
    ((5067.82, -515.245, 297.125), 0),
    ((5064.62, -521.17, 297.801), 0),
    ((5053.22, -530.739, 297.801), 0),
    ((5045.73, -538.311, 297.801), 0),
    ((5039.69, -548.112, 297.801), 0),
    ((5038.78, -557.588, 300.787), 0),
    ((5042.01, -566.749, 303.838), 0),
    ((5050.56, -568.149, 306.782), 0),
    ((5056.98, -564.674, 309.342), 0),
    ((5060.79, -556.801, 311.936), 0),
    ((5059.58, -551.626, 313.221), 0),
    ((5062.83, -541.994, 313.221), 0),
    ((5063.55, -531.288, 313.221), 0),
    ((5057.93, -523.088, 313.221), 0),
    ((5049.47, -519.36, 313.221), 0),
    ((5040.79, -519.809, 313.221), 0),
    ((5034.3, -515.361, 313.948), 0),
    ((5032.0, -505.532, 314.663), 0),
    ((5029.92, -495.645, 316.821), 0),
    ((5028.87, -487.0, 318.179), 0),
    ((5028.11, -475.531, 318.839), 0),
    ((5027.76, -465.442, 320.643), 0),
    ((5019.96, -460.892, 321.969), 0),
    ((5009.43, -464.793, 321.248), 0),
    ((4999.57, -468.062, 319.426), 0),
    ((4992.03, -468.128, 317.894), 0),
    ((4988.17, -461.293, 316.369), 0),
    ((4990.62, -447.459, 317.104), 0),
    ((4993.48, -438.643, 318.272), 0),
    ((4995.45, -430.178, 318.462), 0),
    ((4993.56, -422.876, 318.864), 0),
    ((4985.4, -420.864, 320.205), 0),
    ((4976.52, -426.168, 323.112), 0),
    ((4969.83, -429.755, 325.029), 0),
    ((4960.7, -425.44, 325.834), 0),
    ((4955.45, -418.765, 327.433), 0),
    ((4949.7, -408.796, 328.004), 0),
    ((4940.02, -403.222, 329.956), 0),
    ((4934.98, -401.475, 330.898), 0),
    ((4928.69, -399.302, 331.744), 0),
    ((4926.94, -398.436, 333.079), 0),
    ((4916.16, -393.822, 333.729), 0),
    ((4908.39, -396.217, 333.217), 0),
    ((4905.61, -396.535, 335.05), 0),
    ((4897.88, -395.245, 337.346), 0),
    ((4895.21, -388.203, 339.295), 0),
    ((4896.94, -382.429, 341.04), 0),
    ((4901.88, -378.799, 342.771), 0),
    ((4908.09, -380.635, 344.597), 0),
    ((4911.91, -385.818, 346.491), 0),
    ((4910.1, -393.444, 348.798), 0),
    ((4903.5, -396.947, 350.812), 0),
    ((4898.08, -394.226, 351.821), 0),
    ((4891.33, -393.436, 351.801), 0),
    ((4881.2, -395.211, 351.59), 0),
    ((4877.84, -395.536, 349.713), 0),
    ((4873.97, -394.919, 349.844), 5000),
    ((4873.97, -394.919, 349.844), 3000),
    ((4873.97, -394.919, 349.844), 2000),
    ((4873.97, -394.919, 349.844), 0),
    ((4873.97, -394.919, 349.844), 5000),
    ((4873.97, -394.919, 349.844), 1000),
    ((4863.02, -394.521, 350.65), 0),
    ((4848.7, -397.612, 351.215), 0),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_captive_starts_rescue_and_only_arei_starts_ancient_spirit() {
        assert!(starts(CAPTURED, RESCUE));
        assert!(starts(AREI, ANCIENT_SPIRIT));
        assert!(!starts(ARMED, RESCUE));
        assert!(!starts(CAPTURED, ANCIENT_SPIRIT));
        assert!(!starts(AREI, RESCUE));
    }

    #[test]
    fn only_the_last_distinct_irontree_death_unlocks_dialogue() {
        let mut step = FelwoodStep::Ambush(vec![31, 32, 33]);
        assert!(!ambusher_died(&mut step, 30));
        assert!(ambusher_died(&mut step, 32));
        assert!(!ambusher_died(&mut step, 32));
        assert!(ambusher_died(&mut step, 31));
        assert_eq!(step, FelwoodStep::Ambush(vec![33]));
        assert!(ambusher_died(&mut step, 33));
        assert_eq!(step, FelwoodStep::Dialogue(1));
        assert!(!ambusher_died(&mut step, 33));
        assert_eq!(
            IRONTREE.last(),
            Some(&((6574.57, -1204.59, 443.216), 19000))
        );
    }

    #[test]
    fn only_armed_arkonarin_uses_mortal_strike_and_cleave_retries_independently() {
        let (mut strike, mut cleave) = (5000, 1000);
        rotation(CAPTURED, 5000, &mut strike, &mut cleave, |_| {
            panic!("unarmed")
        });
        let mut casts = Vec::new();
        rotation(ARMED, 5000, &mut strike, &mut cleave, |spell| {
            casts.push(spell);
            (spell == 16856).then_some(3000)
        });
        assert_eq!(casts, [16856, 15496]);
        assert_eq!((strike, cleave), (15000, 1000));
        rotation(ARMED, 5100, &mut strike, &mut cleave, |spell| {
            assert_eq!(spell, 15496);
            Some(0)
        });
        assert_eq!((strike, cleave), (15000, 8100));
        rotation(AREI, 15000, &mut strike, &mut cleave, |spell| {
            assert_eq!(spell, 5337);
            Some(0)
        });
        assert_eq!((strike, cleave), (18000, 8100));
    }

    #[test]
    fn each_ooze_despawns_only_for_its_own_jar() {
        assert!(jar_despawns(7086, 15698));
        assert!(jar_despawns(7092, 15699));
        assert!(!jar_despawns(7086, 15699));
        assert!(!jar_despawns(7092, 15698));
        assert!(!jar_despawns(7093, 15699));
    }

    #[test]
    fn rescue_runs_to_the_chest_then_again_after_credit() {
        assert_eq!(JAEDENAR.len(), 112);
        assert_eq!(
            &JAEDENAR[38..=40],
            &[((5110.13, -532.123, 296.677), 4000); 3]
        );
        assert_eq!(
            JAEDENAR[104..=109].iter().map(|p| p.1).collect::<Vec<_>>(),
            [5000, 3000, 2000, 0, 5000, 1000]
        );
        let runs = (0..112).filter(|&p| running(RESCUE, p)).collect::<Vec<_>>();
        assert_eq!(runs, [35, 36, 37, 38, 39, 40, 41, 42, 43, 110, 111]);
        assert!(!(0..37).any(|p| running(ANCIENT_SPIRIT, p)));
    }
}
