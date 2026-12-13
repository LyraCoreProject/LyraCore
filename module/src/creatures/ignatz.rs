//! Stinky's Escape, Dustwallow Marsh. Only active escorts schedule work.
use super::{
    eventai::{self, RelayFlagOperation},
    leg::ScriptedMove,
    presentation::{apply_relay_faction, apply_relay_npc_flags, apply_relay_stand_state},
    tick::game_creature_spline,
};
use crate::encounter::dungeons::dialogue;
use crate::{game_creature_spawn, game_gameobject, game_world_entity, WorldEntity};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(crate) const ENTRY: u32 = 4880;
const QUESTS: [u32; 2] = [1222, 1270];

// script_waypoint 4880, indexed by point, with the wait after arrival in ms.
const PATH: [((f32, f32, f32), u32); 25] = [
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

#[table(accessor = game_ignatz_escort, scheduled(advance_ignatz))]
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
}
crate::outside_table_catalog!(game_ignatz_escort);

fn schedule(ctx: &ReducerContext, delay_ms: u64) -> ScheduleAt {
    crate::time::schedule_time(
        ctx,
        crate::time::now(ctx) + TimeDuration::from_micros(delay_ms as i64 * 1000),
    )
}

pub(crate) fn accept(ctx: &ReducerContext, actor: u64, player: u64, quest: u32) {
    if !QUESTS.contains(&quest) {
        return;
    }
    let escorts = ctx.db.game_ignatz_escort();
    let life = super::current_life_seq(ctx, actor);
    if let Some(old) = escorts.actor().find(actor) {
        if old.life == life {
            return;
        }
        escorts.actor().delete(actor);
    }
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor)
        .is_none_or(|unit| unit.dead || unit.in_combat())
    {
        return;
    }
    let _ = apply_relay_faction(ctx, actor, 113, false);
    let _ = apply_relay_stand_state(ctx, actor, 0);
    let _ = apply_relay_npc_flags(ctx, actor, u32::MAX, RelayFlagOperation::Remove);
    escorts.insert(IgnatzEscort {
        scheduled_id: 0,
        scheduled_at: schedule(ctx, 1000),
        actor,
        life,
        player,
        quest,
        next: 0,
        elapsed_ms: 0,
        last_ms: crate::time::now_ms(ctx),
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

fn say_to(ctx: &ReducerContext, actor: u64, text: u32, target: u64) {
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

fn party_in_range(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> bool {
    let entities = ctx.db.game_world_entity();
    let local = |member: &WorldEntity| {
        crate::helpers::in_same_partition(member, unit.map_id, unit.instance_id)
    };
    let Some(owner) = entities.guid().find(player).filter(local) else {
        return false;
    };
    let center = crate::world::position(ctx, unit);
    let near =
        |member: &WorldEntity| center.dist_sq(&crate::world::position(ctx, member)) <= 100. * 100.;
    if near(&owner) {
        return true;
    }
    crate::quest::script_group(ctx, player).is_none_or(|members| {
        members.into_iter().any(|guid| {
            guid != player
                && entities
                    .guid()
                    .find(guid)
                    .filter(local)
                    .is_some_and(|member| near(&member))
        })
    })
}

fn disappear(ctx: &ReducerContext, actor: u64) {
    super::despawn_creature_entity(ctx, actor);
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
    match point {
        0 => dialogue::say_by_guid(ctx, unit.guid, 1610),
        4 => dialogue::say_by_guid(ctx, unit.guid, 1611),
        8 => dialogue::say_by_guid(ctx, unit.guid, 1612),
        16 => bogbean(ctx, unit, true),
        18 => {
            let _ = apply_relay_stand_state(ctx, unit.guid, 8);
        }
        24 => say_to(ctx, unit.guid, 1618, row.player),
        _ => {}
    }
    if let Some(quest) = credit_at(point, |&q| {
        crate::quest::quest_is_incomplete(ctx, row.player, q)
    }) {
        crate::quest::group_event_happened(ctx, row.player, unit, quest);
    }
    eventai::movement::apply(
        ctx,
        unit.guid,
        eventai::current_definition_revision(ctx, unit.guid),
        eventai::MovementOperation::SetHome(eventai::HomePosition::Current),
    );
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

fn wait_before(next: u8) -> u64 {
    match next {
        0 => 2500,
        _ => u64::from(PATH[usize::from(next - 1)].1) + 1,
    }
}

fn advance(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort, delta: u64) -> u64 {
    let before = row.elapsed_ms;
    row.elapsed_ms += delta;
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
    let wait = wait_before(row.next);
    if row.elapsed_ms < wait {
        return wait - row.elapsed_ms;
    }
    let (to, _) = PATH[usize::from(row.next)];
    let now = crate::time::now_micros(ctx);
    let mut leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    if !crate::world::leg_in_flight(unit, leg.as_ref(), now) {
        let at = crate::world::position_on_leg(unit, leg.as_ref(), now);
        if (at.x - to.0).hypot(at.y - to.1) <= 0.5 {
            reached(ctx, unit, row);
            return wait_before(row.next);
        }
        let movement = ScriptedMove {
            to,
            run: false,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        };
        if let Err(error) = movement.start(ctx, unit.guid) {
            spacetimedb::log::warn!("Ignatz waypoint {}: {error}", row.next);
            return 1000;
        }
        leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    }
    leg.map_or(1000, |leg| {
        (leg.start_micros + u64::from(leg.dur_ms) * 1000)
            .saturating_sub(now)
            .div_ceil(1000)
    })
}

#[reducer]
pub fn advance_ignatz(ctx: &ReducerContext, row: IgnatzEscort) {
    let escorts = ctx.db.game_ignatz_escort();
    if !crate::time::scheduler_authorized(ctx) || !escorts.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|unit| {
            unit.entry == ENTRY && !unit.dead && super::current_life_seq(ctx, unit.guid) == row.life
        })
    else {
        return;
    };
    let mut row = row;
    let now = crate::time::now_ms(ctx);
    let delta = now.saturating_sub(row.last_ms);
    row.last_ms = now;
    let delay = if unit.in_combat() || eventai::movement::returning_home(ctx, row.actor) {
        1000
    } else if !party_in_range(ctx, &unit, row.player) {
        crate::quest::fail_script_group(ctx, row.player, row.quest);
        disappear(ctx, row.actor);
        return;
    } else {
        advance(ctx, &unit, &mut row, delta)
    };
    if usize::from(row.next) == PATH.len() {
        disappear(ctx, row.actor);
        return;
    }
    row.scheduled_id = 0;
    row.scheduled_at = schedule(ctx, delay.clamp(1, 1000));
    escorts.insert(row);
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(wait_before(0), 2500);
        assert_eq!(wait_before(5), 3001);
        assert_eq!(wait_before(9), 5001);
        assert_eq!(cues(17, 0, 3001).collect::<Vec<_>>(), [1614]);
        assert_eq!(cues(17, 3001, 4200).collect::<Vec<_>>(), [1615]);
        assert_eq!(wait_before(17), 3001);
        assert_eq!(cues(19, 0, 2500).collect::<Vec<_>>(), [0, 1617]);
        assert_eq!(cues(19, 2500, 3001).next(), None);
        assert_eq!(wait_before(19), 3001);
    }
}
