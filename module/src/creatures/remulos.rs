//! Moonglade, vmangos moonglade.cpp. A single schedule per active Keeper
//! owns both the escort and its summons, even when the player leaves the map.
use super::{
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        movement, MovementOperation, MovementSwitch,
        RelayFlagOperation::{Add, Remove},
    },
    ignatz::{abandoned, disappear},
    leg::ScriptedMove,
    place_temporary_summon,
    presentation::{
        apply_relay_faction, apply_relay_npc_flags, apply_relay_stand_state, apply_relay_unit_flags,
    },
    tick::game_creature_spline,
    SummonLocation,
};
use crate::{
    combat,
    encounter::dungeons::dialogue::{self, say_by_guid as say},
    game_aura, game_creature_ai_broadcast_text, game_threat, game_world_entity, quest,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    time, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::{PACIFIED, PVP, SPAWNING};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration};

pub(crate) const ENTRY: u32 = 11832;
pub(crate) const ERANIKUS: u32 = 15491;
const LEGENDS: u32 = 8447;
const NIGHTMARE: u32 = 8736;
type Point = (f32, f32, f32);

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemulosStep {
    Legends(u8),
    Walk(u8),
    Wave(u8),
    Land,
    Attack,
    Battle(u8),
    Redemption(u8),
    Farewell,
    Dismiss,
}

#[derive(SpacetimeType, Clone, Debug)]
pub struct Priestess {
    pub guid: u64,
    pub point: u8,
}

#[table(accessor = game_remulos_escort, scheduled(advance_remulos))]
pub struct RemulosEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub quest: u32,
    pub step: RemulosStep,
    pub due_ms: u64,
    pub last_ms: u64,
    pub guest: u64,
    pub tyrande: u64,
    pub priestesses: Vec<Priestess>,
    pub following: bool,
    pub witnessed: bool,
    pub healer_point: u8,
    pub absolution_ms: u64,
    pub heal_ms: u64,
    pub starfire_ms: u64,
    pub acid_ms: u64,
    pub noxious_ms: u64,
    pub volley_ms: u64,
    #[default(1000u64)]
    pub range_check_ms: u64,
}
crate::outside_table_catalog!(game_remulos_escort);

fn schedule(ctx: &ReducerContext, ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(ms as i64 * 1000),
    )
}

pub(crate) fn accept(ctx: &ReducerContext, actor: u64, player: u64, quest: u32) {
    let (step, wait) = match quest {
        LEGENDS => (RemulosStep::Legends(0), LEGEND_CUES[0].0),
        NIGHTMARE => (RemulosStep::Walk(0), 2500),
        _ => return,
    };
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor)
        .filter(|u| !u.dead && !u.in_combat() && u.entry == ENTRY)
    else {
        return;
    };
    let escorts = ctx.db.game_remulos_escort();
    let life = super::current_life_seq(ctx, actor);
    if let Some(old) = escorts.actor().find(actor) {
        if old.life == life {
            return;
        }
        escorts.actor().delete(actor);
        cleanup(ctx, &old);
    }
    let _ = apply_relay_npc_flags(ctx, actor, u32::MAX, Remove);
    if quest == LEGENDS {
        dialogue::say_to(ctx, unit, 10866, player);
    }
    let now = time::now_ms(ctx);
    escorts.insert(RemulosEscort {
        scheduled_id: 0,
        scheduled_at: schedule(ctx, 1000),
        actor,
        life,
        player,
        quest,
        step,
        due_ms: now + wait,
        last_ms: now,
        range_check_ms: 1000,
        guest: 0,
        tyrande: 0,
        priestesses: vec![],
        following: false,
        witnessed: false,
        healer_point: 0,
        absolution_ms: 0,
        heal_ms: 10000,
        starfire_ms: 25000,
        acid_ms: 10000,
        noxious_ms: 3000,
        volley_ms: 5000,
    });
}

fn cleanup(ctx: &ReducerContext, row: &RemulosEscort) {
    for guid in row
        .priestesses
        .iter()
        .map(|p| p.guid)
        .chain([row.guest, row.tyrande])
        .filter(|&guid| guid != 0)
    {
        let _ = mobility::force_despawn(ctx, guid, 0);
    }
}

pub(crate) fn died(ctx: &ReducerContext, actor: u64) {
    let escorts = ctx.db.game_remulos_escort();
    if let Some(row) = escorts.actor().find(actor) {
        escorts.actor().delete(actor);
        cleanup(ctx, &row);
        if row.life == super::current_life_seq(ctx, actor) {
            quest::fail_incomplete(ctx, row.player, row.quest);
            pvp(ctx, actor, false);
        }
    }
}

fn pvp(ctx: &ReducerContext, guid: u64, enabled: bool) {
    if let Some(mut u) = ctx.db.game_world_entity().guid().find(guid) {
        if enabled {
            u.unit_flags |= PVP;
        } else {
            u.unit_flags &= !PVP;
        }
        u.update(ctx);
    }
}

fn summon(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    entry: u32,
    (x, y, z): Point,
    orientation: f32,
    lifetime_ms: u32,
    despawn: SummonDespawn,
) -> u64 {
    place_temporary_summon(
        ctx,
        owner,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms,
            despawn,
        },
    )
    .unwrap_or_else(|error| {
        spacetimedb::log::warn!("Remulos summon {entry}: {error}");
        0
    })
}

fn aura(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        spell::cast::resolve::apply_script_auras(ctx, spell_id, guid, &unit, false);
    }
}

fn cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) -> bool {
    let request = CastRequest::new(unit.guid, id, unit.level as u8, target);
    spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok()
}

fn travel(
    ctx: &ReducerContext,
    guid: u64,
    to: Point,
    run: bool,
    pathfinding: bool,
    travel_ms: u32,
) -> u64 {
    let movement = ScriptedMove {
        to,
        run,
        travel_ms,
        pathfinding,
        inform_point: None,
    };
    if let Err(error) = movement.start(ctx, guid) {
        spacetimedb::log::warn!("Remulos movement {guid}: {error}");
    }
    ctx.db
        .game_creature_spline()
        .guid()
        .find(guid)
        .map_or(1, |leg| u64::from(leg.dur_ms))
}

const LAKE: [Point; 6] = [
    (7828.1772, -2246.51, 463.56598),
    (7817.906, -2303.4675, 456.02832),
    (7772.0347, -2325.1624, 454.41455),
    (7753.641, -2305.022, 456.99615),
    (7749.482, -2304.8613, 455.89117),
    (7848.3, -2216.35, 470.888),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum LakeAction {
    Move(usize),
    Say(u32),
    Reply(u32),
    Throw,
    Summon,
    Credit,
}

// Delay before each cue. The source checks dialog timer 5 twice per update.
// Resolve the tie in favor of its first branch (Malfurion 3), after five seconds.
const LEGEND_CUES: &[(u64, LakeAction)] = {
    use LakeAction::*;
    &[
        (3000, Move(0)),
        (7000, Move(1)),
        (9000, Move(2)),
        (8000, Move(3)),
        (5000, Move(4)),
        (4000, Say(10867)),
        (7000, Throw),
        (8000, Summon),
        (3000, Say(10868)),
        (3000, Reply(10869)),
        (8000, Say(10870)),
        (13000, Reply(10871)),
        (16000, Say(10872)),
        (5000, Reply(10873)),
        (11000, Reply(10876)),
        (21000, Reply(10878)),
        (12000, Say(10877)),
        (9000, Say(10879)),
        (7000, Move(3)),
        (1000, Move(2)),
        (8000, Move(1)),
        (7000, Move(0)),
        (6000, Move(5)),
        (11000, Credit),
    ]
};

fn legends(
    ctx: &ReducerContext,
    keeper: &WorldEntity,
    row: &mut RemulosEscort,
    index: u8,
) -> Option<u64> {
    use LakeAction::*;
    let i = usize::from(index);
    match LEGEND_CUES[i].1 {
        Move(point) => {
            // Patch 7 raises Remulos's walk multiplier to 2.8. These are timed
            // MovePoint commands, so the next one may replace an unfinished leg.
            let at = world::position(ctx, keeper);
            let (x, y, z) = LAKE[point];
            let distance = (at.x - x).hypot(at.y - y).hypot(at.z - z);
            travel(
                ctx,
                row.actor,
                LAKE[point],
                false,
                point == 0,
                (distance * 1000. / 7.) as u32,
            );
        }
        Say(10867) => {
            if let Some(actor) = ctx.db.game_world_entity().guid().find(row.actor) {
                dialogue::say_to(ctx, actor, 10867, row.player);
            }
        }
        Say(text) => say(ctx, row.actor, text),
        Reply(text) => say(ctx, row.guest, text),
        Throw => {
            cast(ctx, keeper, 25004, row.actor);
        }
        Summon => {
            row.guest = summon(
                ctx,
                keeper,
                15362,
                (7734.5757, -2312.1187, 452.6795),
                0.068726,
                96000,
                SummonDespawn::Timed,
            );
            if row.guest == 0 {
                disappear(ctx, row.actor);
                return None;
            }
            aura(ctx, row.guest, 10665);
            aura(ctx, row.guest, 24999);
        }
        Credit => {
            quest::group_event_happened(ctx, row.player, keeper, LEGENDS);
            let _ = mobility::respawn(ctx, keeper.map_id, keeper.instance_id, row.actor, true);
            return None;
        }
    }
    row.step = RemulosStep::Legends(index + 1);
    Some(LEGEND_CUES[i + 1].0)
}

// script_waypoint 11832. Point 31 pauses the route permanently.
const RIFT: Point = (7928.52, -2625.95, 492.448);
const HOUSE: Point = (7835.45, -2571.1, 489.289);
const DEFENSE: Point = (7897.28, -2560.65, 487.461);
const PATH: [(Point, u64); 31] = [
    ((7848.39, -2216.36, 470.888), 15000),
    ((7848.39, -2216.36, 470.888), 5000),
    ((7829.79, -2244.84, 463.853), 0),
    ((7819.01, -2304.34, 455.957), 0),
    ((7931.1, -2314.35, 473.054), 0),
    ((7943.55, -2324.69, 477.677), 0),
    ((7952.02, -2351.14, 485.235), 0),
    ((7963.67, -2412.99, 488.953), 0),
    ((7975.18, -2551.6, 490.08), 0),
    ((7948.05, -2570.83, 489.751), 0),
    ((7947.16, -2583.4, 490.066), 0),
    ((7951.09, -2596.22, 489.831), 0),
    ((7948.27, -2610.06, 492.34), 0),
    (RIFT, 14000),
    (RIFT, 12000),
    (RIFT, 5000),
    (RIFT, 13000),
    (RIFT, 11000),
    (RIFT, 5000),
    (RIFT, 3000),
    (RIFT, 10000),
    (RIFT, 12000),
    (RIFT, 6000),
    (RIFT, 7000),
    (RIFT, 0),
    ((7948.27, -2610.06, 492.34), 0),
    ((7952.32, -2594.12, 490.07), 0),
    ((7913.99, -2567.0, 488.331), 0),
    (HOUSE, 6000),
    (HOUSE, 4000),
    (HOUSE, 0),
];

pub(crate) fn conjure_rift(ctx: &ReducerContext, caster: u64) -> bool {
    let escorts = ctx.db.game_remulos_escort();
    let Some(mut row) = escorts.actor().find(caster).filter(|row| {
        row.step == RemulosStep::Walk(17)
            && row.guest == 0
            && row.life == super::current_life_seq(ctx, caster)
    }) else {
        return false;
    };
    let Some(keeper) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|u| u.entry == ENTRY && !u.dead)
    else {
        return false;
    };
    let dragon = summon(
        ctx,
        &keeper,
        ERANIKUS,
        (7881.72, -2651.23, 493.29),
        0.40,
        600000,
        SummonDespawn::TimedOrDead,
    );
    if dragon == 0 {
        return false;
    }
    row.guest = dragon;
    escorts.scheduled_id().update(row);
    aura(ctx, dragon, 17131);
    let _ = apply_relay_unit_flags(ctx, dragon, SPAWNING, Add);
    movement::apply(
        ctx,
        dragon,
        eventai::current_definition_revision(ctx, dragon),
        MovementOperation::SetCombatMovement(MovementSwitch { enabled: false }),
    );
    true
}

fn walk(ctx: &ReducerContext, keeper: &WorldEntity, row: &mut RemulosEscort, point: u8) -> u64 {
    let (to, wait) = PATH[usize::from(point)];
    let at = world::position(ctx, keeper);
    let distance = (at.x - to.0).hypot(at.y - to.1);
    if distance > 0.5 {
        let ms = (distance.hypot(at.z - to.2) * 1000. / 5.5) as u32;
        return travel(ctx, row.actor, to, false, true, ms).max(100);
    }
    movement::apply(
        ctx,
        row.actor,
        eventai::current_definition_revision(ctx, row.actor),
        MovementOperation::SetHome(eventai::HomePosition::Current),
    );
    let dragon = row.guest;
    let directed = |text| {
        if let Some(actor) = ctx.db.game_world_entity().guid().find(row.actor) {
            dialogue::say_to(ctx, actor, text, row.player);
        }
    };
    match point {
        0 => {
            pvp(ctx, row.actor, true);
            directed(11282);
        }
        1 => {
            let _ = apply_relay_faction(ctx, row.actor, 1254, false);
            say(ctx, row.actor, 11283);
        }
        13 => directed(11290),
        14 => say(ctx, row.actor, 11291),
        15 => say(ctx, row.actor, 11292),
        // The cast at 16 starts after the schedule is published, so even an
        // instant spell resolution can bind the dragon to this escort.
        17 => say(ctx, dragon, 11030),
        18 => say(ctx, row.actor, 11293),
        19 => say(ctx, dragon, 11296),
        20 => say(ctx, dragon, 11294),
        21 => say(ctx, row.actor, 11295),
        22 => say(ctx, dragon, 11297),
        23 => say(ctx, dragon, 11298),
        24 => {
            directed(11300);
            travel(ctx, dragon, (7929.86, -2574.88, 505.35), true, false, 0);
        }
        28 => {
            say(ctx, row.actor, 11301);
            let _ = movement::apply_relay_facing(ctx, dragon, Some(row.actor));
            let _ = movement::apply_relay_facing(ctx, row.actor, Some(dragon));
        }
        29 => say(ctx, dragon, 11299),
        30 => {
            say(ctx, row.actor, 11302);
            row.step = RemulosStep::Wave(0);
            return 5000;
        }
        _ => {}
    }
    row.step = RemulosStep::Walk(point + 1);
    wait + 1
}

const SHADOWS: [Point; 6] = [
    (7832.78, -2604.57, 489.29),
    (7826.68, -2538.46, 489.30),
    (7811.48, -2573.20, 488.49),
    (7888.32, -2566.25, 487.02),
    (7946.12, -2577.10, 489.97),
    (7963., -2492.03, 487.84),
];

fn nearby(ctx: &ReducerContext, unit: &WorldEntity, (x, y, z): Point, radius: f32) -> Point {
    let fraction = || ctx.random::<u32>() as f32 / u32::MAX as f32;
    let angle = fraction() * std::f32::consts::TAU;
    let distance = radius * fraction().sqrt();
    let x = x + angle.cos() * distance;
    let y = y + angle.sin() * distance;
    (
        x,
        y,
        crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, z),
    )
}

fn engage(ctx: &ReducerContext, guid: u64, target: u64) {
    if guid != 0 {
        crate::threat::add_threat(ctx, guid, target, 0);
        combat::answer_creature_help(ctx, guid, target);
    }
}

fn wave_plan(count: u8, roll: u32) -> (usize, usize, bool, u8) {
    // The four fixed spawns count as a turn. The first random
    // turn happens in the same update.
    let turn = count.max(1);
    (
        if count == 0 { 4 } else { 0 },
        3 + (roll % 2) as usize,
        turn.is_multiple_of(2),
        turn + 1,
    )
}

fn wave(ctx: &ReducerContext, keeper: &WorldEntity, row: &mut RemulosEscort, count: u8) -> u64 {
    let (fixed, random, by_player, next) = wave_plan(count, ctx.random());
    for &at in &SHADOWS[..fixed] {
        engage(
            ctx,
            summon(ctx, keeper, 15629, at, 0., 0, SummonDespawn::WithCorpse),
            row.actor,
        );
    }
    if fixed != 0 {
        say(ctx, row.guest, 11304);
    }
    let center = if by_player {
        ctx.db
            .game_world_entity()
            .guid()
            .find(row.player)
            .filter(|u| crate::helpers::in_same_partition(u, keeper.map_id, keeper.instance_id))
            .map(|u| world::position(ctx, &u).point())
    } else {
        Some(SHADOWS[3 + ctx.random::<u32>() as usize % 3])
    };
    if let Some(center) = center {
        for _ in 0..random {
            let mut at = nearby(ctx, keeper, center, if by_player { 20. } else { 10. });
            if by_player {
                at.2 += 2.;
            }
            let lifetime = if by_player { 30000 } else { 50000 };
            engage(
                ctx,
                summon(
                    ctx,
                    keeper,
                    15629,
                    at,
                    0.,
                    lifetime,
                    SummonDespawn::TimedOutOfCombat,
                ),
                row.actor,
            );
        }
    }
    if next == 10 {
        row.step = RemulosStep::Land;
        let hover = ctx
            .db
            .game_aura()
            .by_target()
            .filter(&row.guest)
            .filter(|a| a.spell_id == 17131)
            .collect();
        spell::shed_auras(ctx, hover);
        travel(ctx, row.guest, (7912.98, -2568.99, 488.71), true, false, 0)
    } else {
        row.step = RemulosStep::Wave(next);
        20000 + u64::from(ctx.random::<u32>() % 10001)
    }
}

fn keeper_combat(ctx: &ReducerContext, keeper: &WorldEntity, row: &mut RemulosEscort, delta: u64) {
    use combat::engage::Relation;
    row.heal_ms = row.heal_ms.saturating_sub(delta);
    row.starfire_ms = row.starfire_ms.saturating_sub(delta);
    if row.heal_ms == 0 {
        let at = world::position(ctx, keeper);
        let injured =
            crate::helpers::entities_near(ctx, keeper.map_id, keeper.instance_id, at.x, at.y, 100.)
                .into_iter()
                .filter(|u| {
                    !u.dead
                        && u.health < u.max_health
                        && at.dist_sq(&world::position(ctx, u)) <= 10000.
                        && matches!(
                            combat::engage::relation(ctx, keeper, u),
                            Relation::SelfUnit | Relation::Friendly
                        )
                })
                .max_by_key(|u| u.max_health - u.health);
        if let Some(unit) = injured {
            cast(
                ctx,
                keeper,
                [23381, 20664, 20665][ctx.random::<u32>() as usize % 3],
                unit.guid,
            );
        }
        row.heal_ms = 10000;
    }
    if row.starfire_ms == 0 {
        let targets: Vec<_> = ctx
            .db
            .game_threat()
            .by_creature()
            .filter(&row.actor)
            .map(|t| t.source_guid)
            .collect();
        if !targets.is_empty()
            && cast(
                ctx,
                keeper,
                21668,
                targets[ctx.random::<u32>() as usize % targets.len()],
            )
        {
            row.starfire_ms = 20000;
        }
    }
}

const TYRANDE_PATH: [Point; 6] = [
    (7955.826, -2369.3809, 486.53754),
    (7972.299, -2519.7449, 487.8632),
    (7976.1514, -2549.361, 490.07983),
    (7939.4834, -2577.44, 488.61533),
    (7888.32, -2566.25, 487.02),
    (7901.83, -2565.24, 488.04),
];

fn advance_healer(
    ctx: &ReducerContext,
    dragon: &WorldEntity,
    guid: u64,
    point: &mut u8,
    tyrande: bool,
    now: u64,
    absolution: &mut u64,
) {
    if guid == 0 || *point > 5 {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let leg = ctx.db.game_creature_spline().guid().find(guid);
    if world::leg_in_flight(&unit, leg.as_ref(), time::now_micros(ctx)) {
        return;
    }
    match *point {
        0..=3 => {
            let mut to = TYRANDE_PATH[usize::from(*point) + 1];
            if !tyrande && matches!(*point, 0 | 3) {
                to = nearby(ctx, dragon, to, if *point == 0 { 10. } else { 5. });
            }
            travel(ctx, guid, to, tyrande || *point != 3, *point != 1, 0);
        }
        4 => {
            crate::mount::dismount(ctx, guid);
            if !tyrande {
                engage(ctx, guid, dragon.guid);
                *point = 6;
                return;
            }
            if *absolution == 0 {
                say(ctx, guid, 11317);
                *absolution = now + 5000;
            }
            if now < *absolution {
                return;
            }
            travel(ctx, guid, TYRANDE_PATH[5], false, false, 0);
        }
        5 => {
            cast(ctx, &unit, 23017, guid);
            say(ctx, guid, 11310);
        }
        _ => return,
    }
    *point += 1;
}

const THRESHOLDS: [u32; 8] = [85, 83, 75, 35, 31, 27, 25, 20];
fn crossed(health: u32, max: u32, index: u8) -> bool {
    u64::from(health) * 100 < u64::from(max) * u64::from(THRESHOLDS[usize::from(index)])
}

fn cease(ctx: &ReducerContext, unit: &WorldEntity) {
    combat::engage::script_combat_stop(ctx, unit);
    spell::shed_auras(
        ctx,
        ctx.db.game_aura().by_target().filter(&unit.guid).collect(),
    );
}

// A stationary Eranikus favors attackers he can reach while his victim is away.
fn prefer_melee(ctx: &ReducerContext, dragon: &WorldEntity) {
    use combat::reach::{in_melee_reach, MeleeBody};
    let body = MeleeBody::of(ctx, dragon);
    let reachable = |guid: u64| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|u| !u.dead && in_melee_reach(&body, &MeleeBody::of(ctx, &u)))
    };
    if dragon.target_guid == 0 || reachable(dragon.target_guid) {
        return;
    }
    let threats = ctx.db.game_threat();
    for mut threat in threats.by_creature().filter(&dragon.guid) {
        if reachable(threat.source_guid) {
            threat.threat = crate::threat::threat_after_percent_scale(threat.threat, 5);
            threats.id().update(threat);
        }
    }
}

fn battle(
    ctx: &ReducerContext,
    keeper: &WorldEntity,
    dragon: &WorldEntity,
    row: &mut RemulosEscort,
    index: u8,
    delta: u64,
) -> u64 {
    prefer_melee(ctx, dragon);
    if crossed(dragon.health, dragon.max_health, index) {
        match THRESHOLDS[usize::from(index)] {
            85 => {
                say(ctx, dragon.guid, 11306);
                row.tyrande = summon(
                    ctx,
                    dragon,
                    15633,
                    TYRANDE_PATH[0],
                    0.,
                    0,
                    SummonDespawn::AtDeath,
                );
                say(ctx, row.tyrande, 11309);
            }
            83 => {
                for _ in 0..7 {
                    let at = nearby(ctx, dragon, TYRANDE_PATH[0], 10.);
                    let guid = summon(ctx, dragon, 15634, at, 0., 0, SummonDespawn::AtDeath);
                    if guid != 0 {
                        let _ = apply_relay_faction(ctx, guid, 495, false);
                        row.priestesses.push(Priestess { guid, point: 0 });
                    }
                }
            }
            75 => say(ctx, dragon.guid, 11306),
            35 => say(ctx, dragon.guid, 11314),
            31 => say(ctx, row.tyrande, 11311),
            27 => say(ctx, row.tyrande, 11312),
            25 => say(ctx, dragon.guid, 11315),
            20 => {
                say(ctx, dragon.guid, 11316);
                cease(ctx, dragon);
                // Eranikus retains the nearby Keeper for the final group event.
                row.witnessed = world::distance_sq(ctx, keeper, dragon) <= 50. * 50.;
                if row.witnessed {
                    cease(ctx, keeper);
                }
                for priestess in row.priestesses.drain(..) {
                    let _ = mobility::force_despawn(ctx, priestess.guid, 0);
                }
                let _ = apply_relay_faction(ctx, dragon.guid, 35, false);
                let _ = apply_relay_unit_flags(ctx, dragon.guid, SPAWNING | PACIFIED, Add);
                row.step = RemulosStep::Redemption(0);
                return 5000;
            }
            _ => unreachable!(),
        }
        row.step = RemulosStep::Battle(index + 1);
    }
    advance_healer(
        ctx,
        dragon,
        row.tyrande,
        &mut row.healer_point,
        true,
        row.last_ms,
        &mut row.absolution_ms,
    );
    for priestess in &mut row.priestesses {
        advance_healer(
            ctx,
            dragon,
            priestess.guid,
            &mut priestess.point,
            false,
            row.last_ms,
            &mut row.absolution_ms,
        );
    }
    for (timer, id, period) in [
        (&mut row.acid_ms, 24839, 15000),
        (&mut row.noxious_ms, 24818, 30000),
        (&mut row.volley_ms, 25586, 25000),
    ] {
        *timer = timer.saturating_sub(delta);
        if *timer == 0 && cast(ctx, dragon, id, dragon.guid) {
            *timer = period;
        }
    }
    250
}

fn redemption(
    ctx: &ReducerContext,
    dragon: &WorldEntity,
    row: &mut RemulosEscort,
    phase: u8,
) -> u64 {
    row.step = RemulosStep::Redemption(phase + 1);
    match phase {
        0 => {
            spell::interrupt_non_melee_spells(ctx, row.tyrande, 0);
            let _ = apply_relay_stand_state(ctx, row.tyrande, 8);
            say(ctx, row.tyrande, 11319);
            // WorldBroadcastTextBuilder sends a neutral system line with no speaker.
            if let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(11313u32) {
                for player in crate::native::world_session_characters(ctx) {
                    crate::native::battleground::chat(
                        ctx,
                        player,
                        lyracore_protocol::codec::BattlegroundChat::SystemNeutral,
                        0,
                        &line.male_text,
                    );
                }
            }
            let _ = apply_relay_stand_state(ctx, dragon.guid, 7);
            5000
        }
        1 => {
            say(ctx, row.tyrande, 11320);
            6000
        }
        2 => {
            cast(ctx, dragon, 25846, dragon.guid);
            5000
        }
        3 => {
            let _ = apply_relay_stand_state(ctx, dragon.guid, 0);
            travel(
                ctx,
                dragon.guid,
                (7906.57, -2565.63, 488.39),
                false,
                false,
                0,
            )
        }
        4 => {
            say(ctx, dragon.guid, 11323);
            11000
        }
        5 => {
            say(ctx, dragon.guid, 11324);
            11000
        }
        6 => {
            say(ctx, dragon.guid, 11326);
            13000
        }
        7 => {
            say(ctx, dragon.guid, 11327);
            7000
        }
        8 => {
            let _ = apply_relay_stand_state(ctx, row.tyrande, 0);
            let _ = mobility::force_despawn(ctx, row.tyrande, 9000);
            if row.witnessed {
                quest::group_event_happened(ctx, row.player, dragon, NIGHTMARE);
            }
            pvp(ctx, row.actor, false);
            if let Some(unit) = ctx.db.game_world_entity().guid().find(dragon.guid) {
                let _ = super::rest::play_emote(ctx, unit, 2, 0);
            }
            let _ = mobility::force_despawn(ctx, dragon.guid, 2000);
            row.step = RemulosStep::Farewell;
            3000
        }
        _ => unreachable!(),
    }
}

fn advance(
    ctx: &ReducerContext,
    keeper: &WorldEntity,
    row: &mut RemulosEscort,
    delta: u64,
) -> Option<u64> {
    use RemulosStep::*;
    match row.step {
        Legends(i) => return legends(ctx, keeper, row, i),
        Walk(i) if i < 17 => return Some(walk(ctx, keeper, row, i)),
        Farewell => {
            say(ctx, row.actor, 11303);
            row.step = RemulosStep::Dismiss;
            return Some(3000);
        }
        Dismiss => {
            say(ctx, row.actor, 11329);
            disappear(ctx, row.actor);
            return None;
        }
        _ => {}
    }
    let Some(dragon) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.guest)
        .filter(|u| u.entry == ERANIKUS && !u.dead)
    else {
        cleanup(ctx, row);
        disappear(ctx, row.actor);
        return None;
    };
    Some(match row.step {
        Walk(i) => walk(ctx, keeper, row, i),
        Wave(count) => wave(ctx, keeper, row, count),
        Land => {
            let _ = super::rest::play_emote(ctx, dragon, 293, 0);
            say(ctx, row.guest, 11305);
            row.step = Attack;
            1000
        }
        Attack => {
            let _ = apply_relay_unit_flags(ctx, row.guest, SPAWNING, Remove);
            engage(ctx, row.guest, row.actor);
            row.step = Battle(0);
            250
        }
        Battle(index) => {
            if !dragon.in_combat() && !crossed(dragon.health, dragon.max_health, 7) {
                cleanup(ctx, row);
                disappear(ctx, row.actor);
                return None;
            }
            battle(ctx, keeper, &dragon, row, index, delta)
        }
        Redemption(phase) => redemption(ctx, &dragon, row, phase),
        _ => unreachable!(),
    })
}

#[reducer]
pub fn advance_remulos(ctx: &ReducerContext, row: RemulosEscort) {
    use RemulosStep::*;
    let escorts = ctx.db.game_remulos_escort();
    if !time::scheduler_authorized(ctx) || !escorts.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let Some(keeper) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|u| {
            u.entry == ENTRY && !u.dead && super::current_life_seq(ctx, row.actor) == row.life
        })
    else {
        cleanup(ctx, &row);
        return;
    };
    let mut row = row;
    let now = time::now_ms(ctx);
    let delta = now.saturating_sub(row.last_ms);
    row.last_ms = now;
    let busy = keeper.in_combat() || movement::returning_home(ctx, row.actor);
    if row.quest == LEGENDS {
        if !busy
            && abandoned(
                ctx,
                &keeper,
                row.player,
                LEGENDS,
                &mut row.range_check_ms,
                delta,
            )
        {
            cleanup(ctx, &row);
            disappear(ctx, row.actor);
            return;
        }
        if !quest::quest_is_incomplete(ctx, row.player, LEGENDS) {
            cleanup(ctx, &row);
            let _ = mobility::respawn(ctx, keeper.map_id, keeper.instance_id, row.actor, true);
            return;
        }
    } else {
        if busy && matches!(row.step, Walk(_)) {
            row.due_ms += delta;
        }
        if keeper.in_combat() && matches!(row.step, Walk(_) | Wave(_) | Land | Attack | Battle(_)) {
            keeper_combat(ctx, &keeper, &mut row, delta);
        }
        if keeper.in_combat() && matches!(row.step, Wave(2..)) {
            row.following = true;
        }
        if !busy && matches!(row.step, Wave(2..)) {
            let leg = ctx.db.game_creature_spline().guid().find(row.actor);
            if !world::leg_in_flight(&keeper, leg.as_ref(), time::now_micros(ctx)) {
                let at = world::position(ctx, &keeper);
                // EnterEvadeMode follows the escort owner within 200 yards.
                let owner = row
                    .following
                    .then(|| ctx.db.game_world_entity().guid().find(row.player))
                    .flatten()
                    .filter(|u| {
                        crate::helpers::in_same_partition(u, keeper.map_id, keeper.instance_id)
                    })
                    .map(|u| world::position(ctx, &u))
                    .filter(|to| at.dist_sq(to) <= 200. * 200.);
                if let Some(to) = owner {
                    if at.dist_sq(&to) > 4. {
                        super::leg::distance_from(ctx, row.actor, row.player, 1.);
                    }
                } else {
                    let distance = (at.x - DEFENSE.0).hypot(at.y - DEFENSE.1);
                    if distance > 0.5 {
                        travel(
                            ctx,
                            row.actor,
                            DEFENSE,
                            false,
                            true,
                            (distance * 1000. / 5.5) as u32,
                        );
                    }
                }
            }
        }
    }
    let before = row.step;
    if now >= row.due_ms && !(busy && matches!(row.step, Walk(_))) {
        let Some(delay) = advance(ctx, &keeper, &mut row, delta) else {
            return;
        };
        row.due_ms = now + delay;
    }
    let rift = before == Walk(16) && row.step == Walk(17);
    let delay = if busy && matches!(row.step, Walk(_)) {
        1000
    } else {
        row.due_ms.saturating_sub(now).clamp(1, 1000)
    };
    row.scheduled_id = 0;
    let delay = if !busy && row.quest == LEGENDS {
        delay.min(row.range_check_ms + 1)
    } else {
        delay
    };
    row.scheduled_at = schedule(ctx, delay);
    escorts.insert(row);
    if rift {
        cast(ctx, &keeper, 25813, keeper.guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remulos_waking_legends_returns_home_before_credit() {
        use LakeAction::*;
        let mut elapsed = 0;
        let mut summons = 0;
        let mut replies = Vec::new();
        let mut route = Vec::new();
        for &(wait, action) in LEGEND_CUES {
            elapsed += wait;
            match action {
                Move(point) => route.push(point),
                Summon => summons = elapsed,
                Reply(text) => {
                    assert!((summons..summons + 96000).contains(&elapsed));
                    replies.push(text);
                }
                Credit => {
                    assert_eq!(route, [0, 1, 2, 3, 4, 3, 2, 1, 0, 5]);
                    assert_eq!(wait, 11000);
                }
                _ => {}
            }
        }
        assert_eq!(summons, 51000);
        assert_eq!(replies, [10869, 10871, 10873, 10876, 10878]);
        assert_eq!(LEGEND_CUES.last(), Some(&(11000, Credit)));
    }

    #[test]
    fn remulos_opens_with_two_turns_and_lands_after_ten() {
        assert_eq!(PATH[16], (RIFT, 13000));
        assert_eq!(PATH[30], (HOUSE, 0));
        assert_eq!(wave_plan(0, 0), (4, 3, false, 2));
        let mut count = 0;
        let mut total = 0;
        let mut player_turns = Vec::new();
        while count < 10 {
            let (fixed, random, by_player, next) = wave_plan(count, 1);
            total += fixed + random;
            if by_player {
                player_turns.push(count);
            }
            count = next;
        }
        assert_eq!(count, 10);
        assert_eq!(total, 40);
        assert_eq!(player_turns, [2, 4, 6, 8]);
    }

    #[test]
    fn remulos_eranikus_crosses_each_health_gate_strictly_in_order() {
        for (i, percent) in [85, 83, 75, 35, 31, 27, 25, 20].into_iter().enumerate() {
            assert!(!crossed(percent * 100, 10000, i as u8));
            assert!(crossed(percent * 100 - 1, 10000, i as u8));
        }
        assert!(!crossed(u32::MAX, u32::MAX, 0));
    }
}
