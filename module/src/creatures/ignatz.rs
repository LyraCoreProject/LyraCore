//! Stinky's Escape and the shared waypoint scheduler for active escorts.
use super::{
    ame, arathi_escorts, ashenvale_escorts, barrens_escorts, breen, daphne, erland,
    eventai::{self, RelayFlagOperation},
    grark, jail_break,
    leg::ScriptedMove,
    melizza, miran,
    presentation::{apply_relay_faction, apply_relay_npc_flags, apply_relay_stand_state},
    quest_escorts, remtravel, rinji, tapoke, thousand_needles,
    tick::{game_creature_spline, CreaturePathPoint},
    torek, volcor,
};
use crate::encounter::dungeons::dialogue;
use crate::{game_creature_spawn, game_gameobject, game_world_entity, WorldEntity};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(crate) const ENTRY: u32 = 4880;
const YEHKINYA: u32 = 8579;
// script_waypoint 8579. The pause at point one comes from npc_yehkinyaAI.
const DEPARTURE: Route = &[
    ((-6903.4, -4840.94, 8.464), 0),
    ((-6909.69, -4840.58, 8.3), 3000),
    ((-6914.06, -4926.77, 28.71), 0),
];
const QUESTS: [u32; 2] = [1222, 1270];

// script_waypoint, indexed by point, with the wait after arrival in ms.
pub(super) type Waypoint = ((f32, f32, f32), u32);
pub(super) type Route = &'static [Waypoint];
const PATH: Route = &[
    ((-2646.43, -3436.07, 35.3732), 0),
    ((-2682.3, -3457.25, 34.7593), 0),
    ((-2713.53, -3457.03, 34.2385), 0),
    ((-2725.97, -3458.33, 34.5506), 0),
    ((-2758.55, -3460.63, 31.5362), 3000),
    ((-2776.27, -3484.48, 32.2331), 0),
    ((-2786.71, -3492.94, 31.0815), 0),
    ((-2792.46, -3492.61, 30.9467), 0),
    ((-2796.86, -3487.91, 30.6505), 5000),
    ((-2788.68, -3502.16, 30.8896), 0),
    ((-2788.7, -3510.47, 30.8427), 0),
    ((-2795.91, -3521.22, 31.1912), 0),
    ((-2806.05, -3515.57, 29.5638), 0),
    ((-2809.99, -3513.27, 30.3906), 0),
    ((-2826.27, -3531.41, 33.0932), 0),
    ((-2830.66, -3567.24, 29.6191), 0),
    ((-2815.27, -3566.94, 30.3434), 3000),
    ((-2819.56, -3591.9, 30.3798), 0),
    ((-2820.35, -3594.76, 31.1295), 3000),
    ((-2838.22, -3589.1, 35.6264), 0),
    ((-2848.4, -3571.17, 37.6296), 0),
    ((-2855.69, -3557.87, 40.0811), 0),
    ((-2864.5, -3550.97, 41.4712), 0),
    ((-2885.06, -3535.7, 34.445), 0),
    ((-2894.79, -3540.09, 34.2761), 0),
];

#[derive(spacetimedb::SpacetimeType)]
pub struct EscortReturn {
    start: CreaturePathPoint,
    attackers: Vec<u64>,
}

#[table(
    accessor = game_ignatz_escort,
    name = "volatile_game_ignatz_escort",
    scheduled(advance_ignatz),
)]
pub struct IgnatzEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub quest: u32,
    pub next: u8,
    pub elapsed_ms: u64,
    pub last_ms: u64,
    #[default(false)]
    pub outrunner_spoke: bool,
    #[default(false)]
    pub rinji_interrupted: bool,
    #[default(None::<Vec<u64>>)]
    pub summons: Option<Vec<u64>>,
    #[default(0u8)]
    pub remaining_summons: u8,
    #[default(1000u64)]
    pub range_check_ms: u64,
    #[default(None::<CreaturePathPoint>)]
    pub destination: Option<CreaturePathPoint>,
    #[default(None::<EscortReturn>)]
    pub interrupted_return: Option<EscortReturn>,
}
crate::outside_table_catalog!(game_ignatz_escort);

fn schedule(ctx: &ReducerContext, delay_ms: u64) -> ScheduleAt {
    crate::time::schedule_time(
        ctx,
        crate::time::now(ctx) + TimeDuration::from_micros(delay_ms as i64 * 1000),
    )
}

fn route(entry: u32, quest: u32) -> Option<(Route, Option<u32>)> {
    if (entry, quest) == (YEHKINYA, 8181) {
        return Some((DEPARTURE, None));
    }
    if (entry, quest) == (breen::ENTRY, breen::QUEST) {
        return Some((&[], None));
    }
    if (entry, quest) == (miran::ENTRY, miran::QUEST) {
        return Some((miran::PATH, None));
    }
    if entry == ENTRY && QUESTS.contains(&quest) {
        Some((PATH, Some(113)))
    } else {
        ame::route(entry, quest)
            .or_else(|| arathi_escorts::route(entry, quest))
            .or_else(|| jail_break::route(entry, quest))
            .or_else(|| erland::route(entry, quest))
            .or_else(|| rinji::route(entry, quest))
            .or_else(|| grark::route(entry, quest))
            .or_else(|| ashenvale_escorts::route(entry, quest))
            .or_else(|| quest_escorts::route(entry, quest))
            .or_else(|| daphne::route(entry, quest))
            .or_else(|| melizza::route(entry, quest))
            .or_else(|| remtravel::route(entry, quest))
            .or_else(|| tapoke::route(entry, quest))
            .or_else(|| volcor::route(entry, quest))
            .or_else(|| torek::route(entry, quest))
            .or_else(|| barrens_escorts::route(entry, quest))
            .or_else(|| thousand_needles::escort(entry, quest).map(|e| (e.path, e.faction)))
            .map(|(path, faction)| (path, (faction != 0).then_some(faction)))
    }
}

pub(crate) fn accept(ctx: &ReducerContext, actor: u64, player: u64, entry: u32, quest: u32) {
    let Some((_, faction)) = route(entry, quest) else {
        return;
    };
    let escorts = ctx.db.game_ignatz_escort();
    let life = super::current_life_seq(ctx, actor);
    if let Some(old) = escorts.actor().find(actor) {
        if old.life == life {
            return;
        }
        escorts.actor().delete(actor);
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor)
        .filter(|unit| unit.entry == entry && !unit.dead && !unit.in_combat())
    else {
        return;
    };
    if quest == jail_break::QUEST && !jail_break::start(ctx, &unit) {
        return;
    }
    // Volcor turns to the player before Start sets the escort's gait.
    if entry == volcor::ENTRY {
        volcor::start(ctx, actor, player, quest);
    }
    // npc_escortAI::Start gives the escort control of movement. Otherwise
    // idle ticks between points send it back to the spawn after 15 yards.
    let _ = eventai::movement::apply_relay_idle(
        ctx,
        actor,
        eventai::RelayMovement::Stationary,
        if running(entry, quest, 0) {
            eventai::RelayForcedMovement::Run
        } else {
            eventai::RelayForcedMovement::Walk
        },
    );
    if let Some(faction) = faction {
        let _ = apply_relay_faction(ctx, actor, faction, false);
    }
    if entry == YEHKINYA {
        say_to(ctx, actor, 10456, player);
    } else if entry == ENTRY {
        let _ = apply_relay_stand_state(ctx, actor, 0);
    } else if matches!(entry, ashenvale_escorts::FEERO | ashenvale_escorts::RUUL) {
        ashenvale_escorts::start(ctx, &unit, player);
    } else if matches!(
        entry,
        quest_escorts::GALEN | quest_escorts::THERYLUNE | quest_escorts::DALINDA
    ) {
        quest_escorts::start(ctx, &unit, player);
    } else if entry == breen::ENTRY {
        breen::start(ctx, unit);
    } else if entry == daphne::ENTRY {
        daphne::start(ctx, actor);
    } else if entry == melizza::ENTRY {
        melizza::start(ctx, &unit);
    } else if entry == remtravel::ENTRY {
        remtravel::start(ctx, actor, player);
    } else if entry == tapoke::ENTRY {
        tapoke::start(ctx, &unit);
    } else if entry == torek::ENTRY {
        torek::start(ctx, &unit, player);
    } else if matches!(entry, arathi_escorts::KINELORY | arathi_escorts::PROFESSOR) {
        arathi_escorts::start(ctx, &unit, player);
    } else if entry == ame::ENTRY {
        ame::start(ctx, actor);
    } else if entry == erland::ENTRY {
        erland::start(ctx, actor);
    } else if entry == rinji::ENTRY {
        rinji::start(ctx, &unit);
    } else if entry == grark::ENTRY {
        grark::start(ctx, actor);
    } else if let Some(escort) = thousand_needles::escort(entry, quest) {
        escort.start(ctx, unit, player);
    } else if matches!(
        entry,
        barrens_escorts::GILTHARES | barrens_escorts::SHREDDER
    ) {
        barrens_escorts::start(ctx, actor, player, quest);
    }
    let _ = apply_relay_npc_flags(ctx, actor, u32::MAX, RelayFlagOperation::Remove);
    escorts.insert(IgnatzEscort {
        scheduled_id: 0,
        scheduled_at: schedule(
            ctx,
            if volcor::running(entry, quest) {
                1
            } else if entry == tapoke::ENTRY {
                750
            } else {
                1000
            },
        ),
        actor,
        life,
        player,
        quest,
        next: 0,
        destination: None,
        interrupted_return: None,
        elapsed_ms: 0,
        summons: None,
        last_ms: crate::time::now_ms(ctx),
        outrunner_spoke: false,
        rinji_interrupted: false,
        remaining_summons: 0,
        range_check_ms: if entry == breen::ENTRY { 3000 } else { 1000 },
    });
}

pub(crate) fn died(ctx: &ReducerContext, actor: u64) {
    let escorts = ctx.db.game_ignatz_escort();
    if let Some(row) = escorts.actor().find(actor) {
        escorts.actor().delete(actor);
        if row.life == super::current_life_seq(ctx, actor) {
            crate::quest::fail_script_group(ctx, row.player, row.quest);
        }
    }
}

pub(super) fn say_to(ctx: &ReducerContext, actor: u64, text: u32, target: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(actor) {
        dialogue::say_to(ctx, unit, text, target);
    }
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if ctx.random::<u32>().is_multiple_of(3) {
        let late = ctx
            .db
            .game_ignatz_escort()
            .actor()
            .find(unit.guid)
            .is_some_and(|row| row.next > 15);
        say_to(ctx, unit.guid, if late { 1631 } else { 1630 }, target);
    }
}

fn bogbean(ctx: &ReducerContext, unit: &WorldEntity, reveal: bool) {
    let objects = ctx.db.game_gameobject().by_template_scope().filter((
        20939u32,
        unit.map_id,
        unit.instance_id,
    ));
    let at = crate::world::position(ctx, unit);
    if let Some(plant) = crate::gameobject::nearest_object(
        objects,
        [at.x, at.y, at.z],
        if reveal { 40. } else { 10. },
    ) {
        if reveal && plant.despawned {
            crate::gameobject::respawn(ctx, plant);
        } else if !reveal && !plant.despawned {
            crate::gameobject::deactivate_from_script(ctx, plant, 0);
        }
    }
}

// ScriptedEscortAI checks strictly after one second of non-combat time.
fn range_due(remaining: &mut u64, delta: u64) -> bool {
    if *remaining < delta {
        *remaining = 1000;
        true
    } else {
        *remaining -= delta;
        false
    }
}

pub(super) fn within_escort_range(
    distance_sq: f32,
    escort_radius: f32,
    member_radius: f32,
) -> bool {
    distance_sq < (100.0 + escort_radius + member_radius).powi(2)
}

pub(crate) fn abandoned(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    player: u64,
    quest: u32,
    remaining: &mut u64,
    delta: u64,
) -> bool {
    if !range_due(remaining, delta) {
        return false;
    }
    // Without a local quest taker the escort resets without failing the group.
    match party_in_range(ctx, unit, player) {
        None => true,
        Some(true) => false,
        Some(false) => {
            crate::quest::fail_script_group(ctx, player, quest);
            true
        }
    }
}

fn party_in_range(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> Option<bool> {
    let entities = ctx.db.game_world_entity();
    let local = |member: &WorldEntity| {
        crate::helpers::in_same_partition(member, unit.map_id, unit.instance_id)
    };
    let owner = entities.guid().find(player).filter(local)?;
    let radius = crate::combat::reach::bounding_radius(ctx, unit);
    let center = crate::world::position(ctx, unit);
    let near = |member: &WorldEntity| {
        within_escort_range(
            center.dist_sq(&crate::world::position(ctx, member)),
            radius,
            crate::combat::reach::bounding_radius(ctx, member),
        )
    };
    if near(&owner) {
        return Some(true);
    }
    // An unavailable roster is not evidence of abandonment.
    Some(
        crate::quest::script_group(ctx, player).is_none_or(|members| {
            members.into_iter().any(|guid| {
                guid != player
                    && entities
                        .guid()
                        .find(guid)
                        .filter(local)
                        .is_some_and(|member| near(&member))
            })
        }),
    )
}

pub(super) fn disappear(ctx: &ReducerContext, actor: u64) {
    crate::aoi::disappear(ctx, actor, || super::despawn_creature_entity(ctx, actor));
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(actor) {
        spawn.respawn_at = crate::time::now(ctx)
            + TimeDuration::from_micros(i64::from(spawn.respawn_secs) * 1_000_000);
        spawns.guid().update(spawn);
    }
}

fn credit_at(point: u8, incomplete: impl FnMut(&u32) -> bool) -> Option<u32> {
    if point != 24 {
        return None;
    }
    QUESTS.into_iter().find(incomplete)
}

fn reached(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort) {
    let point = row.next;
    row.next += 1;
    row.elapsed_ms = 0;
    if unit.entry == YEHKINYA {
        if point == 1 {
            let _ = super::presentation::equip_swap(ctx, unit.guid, 0, 0, 0);
            let _ =
                crate::spell::cast_triggered(ctx, unit.guid, 24085, unit.level as u8, unit.guid);
            if let Some(mut npc) = ctx.db.game_world_entity().guid().find(unit.guid) {
                npc.display_id = 1336;
                super::presentation::set_fly(&mut npc, true);
                npc.update(ctx);
            }
        }
    } else if row.quest == jail_break::QUEST {
        row.summons = None;
        jail_break::reached(ctx, unit, row.player, point);
    } else if unit.entry == ENTRY {
        ignatz_reached(ctx, unit, row.player, point);
    } else if matches!(
        unit.entry,
        arathi_escorts::KINELORY | arathi_escorts::PROFESSOR
    ) {
        arathi_escorts::reached(ctx, unit, row.player, point);
    } else if unit.entry == ame::ENTRY {
        ame::reached(ctx, unit, row.player, point);
    } else if unit.entry == erland::ENTRY {
        erland::reached(ctx, unit, row.player, point);
    } else if unit.entry == rinji::ENTRY {
        rinji::reached(ctx, unit, row.player, point);
    } else if unit.entry == grark::ENTRY {
        grark::reached(ctx, unit, row);
    } else if matches!(
        unit.entry,
        ashenvale_escorts::FEERO | ashenvale_escorts::RUUL
    ) {
        ashenvale_escorts::reached(ctx, unit, row, point);
    } else if matches!(
        unit.entry,
        quest_escorts::GALEN | quest_escorts::THERYLUNE | quest_escorts::DALINDA
    ) {
        quest_escorts::reached(ctx, unit, row.player, point);
    } else if unit.entry == daphne::ENTRY {
        daphne::reached(ctx, unit, row.player, point);
    } else if unit.entry == melizza::ENTRY {
        melizza::reached(ctx, unit, row);
    } else if unit.entry == remtravel::ENTRY {
        remtravel::reached(ctx, unit, row.player, point);
    } else if unit.entry == tapoke::ENTRY {
        tapoke::reached(ctx, unit.guid, row.player, point);
    } else if unit.entry == volcor::ENTRY {
        volcor::reached(ctx, unit, row.player, row.quest, point);
    } else if unit.entry == torek::ENTRY {
        torek::reached(ctx, unit, row.player, point);
    } else if unit.entry == miran::ENTRY {
        miran::reached(ctx, unit, row);
    } else if matches!(
        unit.entry,
        thousand_needles::LAKOTA | thousand_needles::PAOKA
    ) {
        thousand_needles::reached(ctx, unit, point, row.player, row.quest);
    } else {
        barrens_escorts::reached(ctx, unit, row.player, point);
    }
    eventai::movement::apply(
        ctx,
        unit.guid,
        eventai::current_definition_revision(ctx, unit.guid),
        eventai::MovementOperation::SetHome(eventai::HomePosition::Current),
    );
}

fn ignatz_reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    match point {
        0 => dialogue::say_by_guid(ctx, unit.guid, 1610),
        4 => dialogue::say_by_guid(ctx, unit.guid, 1611),
        8 => dialogue::say_by_guid(ctx, unit.guid, 1612),
        16 => bogbean(ctx, unit, true),
        18 => {
            let _ = apply_relay_stand_state(ctx, unit.guid, 8);
        }
        24 => say_to(ctx, unit.guid, 1618, player),
        _ => {}
    }
    if let Some(quest) = credit_at(point, |&q| {
        crate::quest::quest_is_incomplete(ctx, player, q)
    }) {
        crate::quest::group_event_happened(ctx, player, unit, quest);
    }
}

// The second line at 16 is spoken on the way to 17, one second after the wait ends.
fn cues(next: u8, before: u64, elapsed: u64) -> impl Iterator<Item = u32> {
    let lines: &[(u64, u32)] = match next {
        17 => &[(3000, 1614), (4000, 1615)],
        19 => &[(1000, 0), (2000, 1617)],
        _ => &[],
    };
    lines
        .iter()
        .filter_map(move |&(when, text)| (before < when && when <= elapsed).then_some(text))
}

fn wait_before(path: Route, next: u8) -> u64 {
    match next {
        0 => 2500,
        _ => u64::from(path[usize::from(next - 1)].1) + 1,
    }
}

fn finished(path: &[Waypoint], next: u8, elapsed_ms: u64) -> bool {
    usize::from(next) == path.len()
        && path
            .last()
            .is_some_and(|&(_, wait)| elapsed_ms >= u64::from(wait))
}

fn running(entry: u32, quest: u32, next: u8) -> bool {
    entry == YEHKINYA
        || matches!(entry, jail_break::DUGHAL | jail_break::TOBIAS)
        || entry == torek::ENTRY
        || entry == ashenvale_escorts::FEERO
        || melizza::running(entry, next)
        || quest_escorts::running(entry, next)
        || volcor::running(entry, quest)
        || daphne::running(entry, next)
        || tapoke::running(entry, next)
        || barrens_escorts::running(entry, next)
        || arathi_escorts::running(entry, next)
        || rinji::running(entry, next)
}

fn flying(entry: u32, next: u8) -> bool {
    entry == YEHKINYA && next == 2
}

fn advance(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    path: Route,
    delta: u64,
) -> u64 {
    let before = row.elapsed_ms;
    row.elapsed_ms += delta;
    if unit.entry == ENTRY {
        ignatz_update(ctx, unit, row, before);
    } else if unit.entry == rinji::ENTRY {
        rinji::update(ctx, row, before);
    } else {
        barrens_escorts::update(ctx, unit, row.player, row.next, before, row.elapsed_ms);
    }
    let wait = if unit.entry == tapoke::ENTRY && row.next == 0 {
        750
    } else {
        wait_before(path, row.next)
    };
    if row.elapsed_ms < wait {
        return wait - row.elapsed_ms;
    }
    if before < wait {
        if unit.entry == YEHKINYA && row.next == 2 {
            dialogue::say_by_guid(ctx, unit.guid, 10457);
        }
        quest_escorts::depart(ctx, unit, row.next);
    }
    let Some(&(to, _)) = path.get(usize::from(row.next)) else {
        return 0;
    };
    let now = crate::time::now_micros(ctx);
    let mut leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    if !crate::world::leg_in_flight(unit, leg.as_ref(), now) {
        let at = crate::world::position_on_leg(unit, leg.as_ref(), now);
        // A landed path can end short. EscortAI retries if the requested
        // waypoint is still over ten yards away. Volcor chains his own points
        // directly from MovementInform, independent of the base AI check.
        if row.destination.take().is_some_and(|end| {
            lyracore_shared::movement_path::distance((at.x, at.y, at.z), (end.x, end.y, end.z))
                <= 0.5
        }) && (volcor::running(unit.entry, row.quest)
            || lyracore_shared::movement_path::distance((at.x, at.y, at.z), to)
                <= 10.0 + crate::combat::reach::bounding_radius(ctx, unit))
        {
            reached(ctx, unit, row);
            return wait_before(path, row.next);
        }
        let movement = ScriptedMove {
            to,
            run: running(unit.entry, row.quest, row.next),
            travel_ms: 0,
            pathfinding: unit.entry != tapoke::ENTRY && !flying(unit.entry, row.next),
            inform_point: None,
        };
        let started = if flying(unit.entry, row.next) {
            movement.start_with_options(ctx, unit.guid, None, 0x48)
        } else {
            movement.start_with_options(ctx, unit.guid, None, 0)
        };
        if let Err(error) = started {
            spacetimedb::log::warn!("Escort {} waypoint {}: {error}", unit.entry, row.next);
            return 1000;
        }
        let previous = leg.map(|spline| spline.spline_id);
        leg = ctx.db.game_creature_spline().guid().find(unit.guid);
        row.destination = leg
            .as_ref()
            .filter(|spline| spline.scripted_point && Some(spline.spline_id) != previous)
            .map(|spline| CreaturePathPoint {
                x: spline.dx,
                y: spline.dy,
                z: spline.dz,
            });
        if row.destination.is_none() {
            return 1000;
        }
    }
    leg.map_or(1000, |leg| {
        (leg.start_micros + u64::from(leg.dur_ms) * 1000)
            .saturating_sub(now)
            .div_ceil(1000)
    })
}

fn ignatz_update(ctx: &ReducerContext, unit: &WorldEntity, row: &IgnatzEscort, before: u64) {
    for text in cues(row.next, before, row.elapsed_ms) {
        match text {
            0 => {
                bogbean(ctx, unit, false);
                let _ = apply_relay_stand_state(ctx, unit.guid, 0);
            }
            1615 => say_to(ctx, unit.guid, text, row.player),
            _ => dialogue::say_by_guid(ctx, unit.guid, text),
        }
    }
}

fn end_escort(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == tapoke::ENTRY {
        tapoke::dismiss(ctx, unit.guid);
    }
    if matches!(unit.entry, remtravel::ENTRY | daphne::ENTRY)
        && eventai::mobility::respawn(ctx, unit.map_id, unit.instance_id, unit.guid, true).is_ok()
    {
        return;
    }
    disappear(ctx, unit.guid);
}

// Unit::SelectHostileTarget and npc_escortAI::EnterEvadeMode. An
// incoming attack is not an entry on the escort's own threat list. Stop
// the attackers but retain their hostile references for their next AI pass.
pub(crate) fn lost_chase(ctx: &ReducerContext, actor: u64) {
    use crate::{combat::engage::game_spell_victim, game_creature_ai_state, game_melee_attack};
    let escorts = ctx.db.game_ignatz_escort();
    let Some(row) = escorts.actor().find(actor) else {
        return;
    };
    let attacks = ctx.db.game_melee_attack();
    if row.life != super::current_life_seq(ctx, actor)
        || attacks.attacker_guid().find(actor).is_some()
        || ctx
            .db
            .game_spell_victim()
            .by_target()
            .filter(actor)
            .next()
            .is_some()
        || crate::threat::threat_list_len(ctx, actor) != 0
        || crate::threat::forced_target(ctx, actor, crate::time::now_ms(ctx)).is_some()
        || crate::spell::charm::is_charmed(ctx, actor)
    {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(unit) = entities.guid().find(actor) else {
        return;
    };
    if !unit.in_combat() || !crate::threat::can_have_threat_list(ctx, &unit) {
        return;
    }
    let Some(start) = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(actor)
        .and_then(|s| s.combat_start)
    else {
        return;
    };
    // Only handle the NPC chase handoff here. Player attacks, commanded
    // pets and creatures without threat lists cannot resume via AI selection.
    let incoming = attacks.by_target().filter(actor).collect::<Vec<_>>();
    if incoming.is_empty()
        || incoming.iter().any(|a| {
            a.ranged_spell_id != 0
                || !entities.guid().find(a.attacker_guid).is_some_and(|u| {
                    u.owner_guid == 0 && crate::threat::can_have_threat_list(ctx, &u)
                })
        })
    {
        return;
    }
    for a in &incoming {
        // AttackStart normally creates this zero-threat reference. A
        // scripted attack may have started before the first damage tick.
        crate::threat::add_threat(ctx, a.attacker_guid, actor, 0);
    }
    crate::combo::forget(ctx, actor);
    crate::spell::source_behavior::remove_auras_on_evade(ctx, actor);
    crate::combat::engage::stop_combat(ctx, actor);
    crate::loot::tag::clear(ctx, actor);
    super::reset_engagement(ctx, actor);
    // POINT_LAST_POINT is interruptible, unlike a home evade. Leave the
    // route destination and the original combat start intact on re-entry.
    let Some(mut row) = escorts.scheduled_id().find(row.scheduled_id) else {
        return;
    };
    let back = ScriptedMove {
        to: (start.x, start.y, start.z),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    };
    if let Err(error) = back.start_with_options(ctx, actor, None, 0) {
        spacetimedb::log::warn!("Escort {actor} return: {error}");
    }
    row.interrupted_return = Some(EscortReturn {
        start,
        attackers: incoming.into_iter().map(|a| a.attacker_guid).collect(),
    });
    escorts.scheduled_id().update(row);
}

// CreatureAI::AttackedBy only answers a real attack. The attacker may
// have lost its hostile reference or selected a higher threat meanwhile.
fn attacks_again(
    actor: u64,
    retained: bool,
    victim: Option<u64>,
    reselect: impl FnOnce() -> Option<u64>,
) -> bool {
    retained && victim.or_else(reselect) == Some(actor)
}

fn resume_attackers(ctx: &ReducerContext, actor: u64, pending: EscortReturn) {
    use crate::{game_melee_attack, game_threat};
    let melee = ctx.db.game_melee_attack();
    for opponent in pending.attackers {
        let retained = ctx
            .db
            .game_threat()
            .by_creature()
            .filter(opponent)
            .any(|r| r.source_guid == actor);
        let victim = || melee.attacker_guid().find(opponent).map(|a| a.target_guid);
        if attacks_again(actor, retained, victim(), || {
            super::cycle::reselect_victim(ctx, opponent);
            victim()
        }) && melee.attacker_guid().find(actor).is_none()
            && !crate::spell::is_action_blocked(ctx, actor)
            && crate::combat::arm_creature_engagement(ctx, actor, opponent, false)
        {
            crate::combat::enter_combat_with(ctx, actor, opponent);
        }
    }
    if melee.attacker_guid().find(actor).is_some() {
        eventai::mobility::change_state(ctx, actor, |s| s.combat_start = Some(pending.start));
    }
}

fn escort_busy(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.in_combat()
        || crate::combat::is_engaged(ctx, unit.guid)
        || eventai::movement::returning_home(ctx, unit.guid)
}

fn update_escort(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    path: Route,
    delta: u64,
    fighting: bool,
) -> Option<u64> {
    let pause = match unit.entry {
        _ if row.quest == jail_break::QUEST => jail_break::pause(ctx, unit, row),
        breen::ENTRY => breen::update(ctx, unit, row, delta),
        melizza::ENTRY => melizza::pause(ctx, unit, row, delta),
        volcor::ENTRY => volcor::pause(ctx, unit, row, delta),
        tapoke::ENTRY => tapoke::pause(ctx, unit, row, delta),
        _ => grark::pause(ctx, unit, row, delta),
    };
    Some(match pause {
        grark::Pause::Finished => return None,
        grark::Pause::Wait(delay) => delay,
        grark::Pause::Walking if fighting => super::SLICED_TICK_MICROS as u64 / 1000,
        grark::Pause::Walking => advance(ctx, unit, row, path, delta),
    })
}

#[reducer]
pub fn advance_ignatz(ctx: &ReducerContext, row: IgnatzEscort) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let escorts = ctx.db.game_ignatz_escort();
    if !escorts.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let mut row = row;
    if let Some(pending) = row.interrupted_return.take() {
        if super::current_life_seq(ctx, row.actor) == row.life
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(row.actor)
                .is_some_and(|u| !u.dead)
        {
            resume_attackers(ctx, row.actor, pending);
        }
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|unit| !unit.dead && super::current_life_seq(ctx, unit.guid) == row.life)
    else {
        return;
    };
    let Some((path, _)) = route(unit.entry, row.quest) else {
        return;
    };
    let now = crate::time::now_ms(ctx);
    let delta = now.saturating_sub(row.last_ms);
    row.last_ms = now;
    let fighting = escort_busy(ctx, &unit);
    let check_range = !(fighting
        || unit.entry == YEHKINYA
        || matches!(unit.entry, jail_break::DUGHAL | jail_break::TOBIAS)
        || unit.entry == breen::ENTRY
        || unit.entry == volcor::ENTRY && usize::from(row.next) == path.len());
    if check_range
        && abandoned(
            ctx,
            &unit,
            row.player,
            row.quest,
            &mut row.range_check_ms,
            delta,
        )
    {
        if row.quest == jail_break::QUEST {
            jail_break::failed(ctx, unit.instance_id);
        }
        end_escort(ctx, &unit);
        return;
    }
    // UpdateEscortAI keeps the ambush timeout and dialogue running in combat.
    if unit.entry == daphne::ENTRY && unit.in_combat() {
        daphne::shoot(ctx, &unit);
    }
    let point = row.next;
    let Some(mut delay) = update_escort(ctx, &unit, &mut row, path, delta, fighting) else {
        return;
    };
    // Unit::Update delivers MovementInform before Creature::Update calls
    // UpdateAI. A zero-wait waypoint sets a 1 ms timer consumed in this
    // same update. Recheck combat and scripted pauses after the callback.
    if row.next != point && delay == 1 && usize::from(row.next) < path.len() {
        let Some(current) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.actor)
            .filter(|u| !u.dead)
        else {
            return;
        };
        let Some(next) =
            update_escort(ctx, &current, &mut row, path, 1, escort_busy(ctx, &current))
        else {
            return;
        };
        delay = next;
    }
    if finished(path, row.next, row.elapsed_ms) {
        end_escort(ctx, &unit);
        return;
    }
    row.scheduled_id = 0;
    let delay = if !check_range {
        delay
    } else {
        delay.min(row.range_check_ms + 1)
    };
    row.scheduled_at = schedule(ctx, delay.clamp(1, 1000));
    escorts.insert(row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_attack_that_resumes_against_the_escort_gets_an_answer() {
        let never = || panic!("should not reselect");
        assert!(!attacks_again(1, false, None, never));
        assert!(!attacks_again(1, true, Some(2), never));
        assert!(!attacks_again(1, true, None, || Some(2)));
        assert!(attacks_again(1, true, None, || Some(1)));
        assert!(attacks_again(1, true, Some(1), never));
    }

    #[test]
    fn yehkinya_pauses_at_one_then_flies_to_the_exported_endpoint() {
        let (path, faction) = route(8579, 8181).unwrap();
        assert_eq!(faction, None);
        assert_eq!(path[1], ((-6909.69, -4840.58, 8.3), 3000));
        assert!(!flying(8579, 1));
        assert!(flying(8579, 2));
        assert_eq!(path[2].0 .2, 28.71);
        assert!(route(8579, 8180).is_none());
    }

    #[test]
    fn escorts_sample_after_each_full_second_of_active_time() {
        let mut remaining = 1000;
        assert!(!range_due(&mut remaining, 350));
        assert!(!range_due(&mut remaining, 650));
        assert!(range_due(&mut remaining, 1));
        assert_eq!(remaining, 1000);
        assert!(range_due(&mut remaining, 1500));
        assert_eq!(remaining, 1000);
    }
    #[test]
    fn escort_group_range_uses_both_radii_and_a_strict_boundary() {
        assert!(within_escort_range(101.0 * 101.0, 1.0, 0.5));
        assert!(!within_escort_range(101.5 * 101.5, 1.0, 0.5));
    }

    #[test]
    fn a_final_wait_keeps_the_escort_present_after_group_credit() {
        let lakota = thousand_needles::escort(thousand_needles::LAKOTA, 4904).unwrap();
        assert!(!finished(lakota.path, 45, 5000));
        assert!(!finished(lakota.path, 46, 4999));
        assert!(finished(lakota.path, 46, 5000));
        assert!(finished(PATH, 25, 0));
    }

    #[test]
    fn ignatz_credits_only_the_first_incomplete_escape_at_the_last_stop() {
        for point in 0..24 {
            assert_eq!(credit_at(point, |_| true), None);
        }
        assert_eq!(PATH[24].0, (-2894.79, -3540.09, 34.2761));
        assert_eq!(credit_at(24, |_| true), Some(1222));
        assert_eq!(credit_at(24, |&quest| quest == 1270), Some(1270));
        assert_eq!(credit_at(24, |_| false), None);
    }

    #[test]
    fn ignatz_spots_the_plant_before_departing_and_finishes_picking_before_walking() {
        assert_eq!(wait_before(PATH, 0), 2500);
        assert_eq!(wait_before(PATH, 5), 3001);
        assert_eq!(wait_before(PATH, 9), 5001);
        assert_eq!(cues(17, 0, 3001).collect::<Vec<_>>(), [1614]);
        assert_eq!(cues(17, 3001, 4200).collect::<Vec<_>>(), [1615]);
        assert_eq!(wait_before(PATH, 17), 3001);
        assert_eq!(cues(19, 0, 2500).collect::<Vec<_>>(), [0, 1617]);
        assert_eq!(cues(19, 2500, 3001).next(), None);
        assert_eq!(wait_before(PATH, 19), 3001);
    }
}
