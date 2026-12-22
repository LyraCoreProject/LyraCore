//! npc_snufflenose_gopher. Only an actual point arrival reveals a tuber.
use super::*;
use crate::gameobject::game_gameobject_template;

const TUBER: u32 = 20920;
const INTERACT_COND: u32 = 4;

#[table(
    accessor = game_snufflenose,
    name = "volatile_game_snufflenose",
    index(accessor = by_instance, btree(columns = [instance])),
)]
pub struct Snufflenose {
    #[primary_key]
    pub actor: u64,
    pub instance: u64,
    pub target: Option<u64>,
    pub found: Vec<u64>,
}

#[table(
    accessor = game_snufflenose_pause,
    name = "volatile_game_snufflenose_pause",
    scheduled(resume_snufflenose),
)]
pub struct SnufflenosePause {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
}

crate::outside_table_catalog!(game_snufflenose);
crate::outside_table_catalog!(game_snufflenose_pause);

pub(super) fn clear(ctx: &ReducerContext, instance: u64) {
    for row in ctx.db.game_snufflenose().by_instance().filter(instance) {
        forget(ctx, row.actor);
    }
}

pub(crate) fn forget(ctx: &ReducerContext, actor: u64) {
    ctx.db.game_snufflenose_pause().actor().delete(actor);
    ctx.db.game_snufflenose().actor().delete(actor);
}

fn pause(ctx: &ReducerContext, actor: u64, seconds: i64) {
    eventai::mobility::set_guardian_stay(ctx, actor, true);
    ctx.db.game_snufflenose_pause().insert(SnufflenosePause {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(
            ctx,
            crate::time::now(ctx) + TimeDuration::from_micros(seconds * 1_000_000),
        ),
        actor,
    });
}

#[reducer]
pub fn resume_snufflenose(ctx: &ReducerContext, row: SnufflenosePause) {
    if crate::time::scheduler_authorized(ctx)
        && ctx
            .db
            .game_snufflenose_pause()
            .scheduled_id()
            .delete(row.scheduled_id)
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.actor)
            .is_some_and(|u| u.entry == 4781 && !u.dead)
    {
        eventai::mobility::set_guardian_stay(ctx, row.actor, false);
    }
}

pub(crate) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    forget(ctx, unit.guid);
    ctx.db.game_snufflenose().insert(Snufflenose {
        actor: unit.guid,
        instance: unit.instance_id,
        target: None,
        found: Vec::new(),
    });
    let _ = apply_relay_faction(ctx, unit.guid, 35, false);
    let _ = eventai::mobility::set_react_state(
        ctx,
        unit.guid,
        crate::creatures::CreatureReactState::Passive,
    );
    say(ctx, unit.guid, 1638);
    pause(ctx, unit.guid, 3);
}

// The negative spawn is hidden until Refresh removes GO_FLAG_INTERACT_COND.
pub(crate) fn visible_flags(entry: u32, flags: u32) -> u32 {
    if entry == TUBER {
        flags & !INTERACT_COND
    } else {
        flags
    }
}

fn nearest(
    from: Point,
    eye_z: f32,
    found: &[u64],
    candidates: impl Iterator<Item = (u64, Point, bool)>,
    mut visible: impl FnMut(Point) -> bool,
) -> Option<(u64, Point)> {
    let mut nearby: Vec<_> = candidates
        .filter_map(|(guid, at, hidden)| {
            let distance =
                (from.0 - at.0).powi(2) + (from.1 - at.1).powi(2) + (from.2 - at.2).powi(2);
            (hidden
                && distance <= 60. * 60.
                && (eye_z - at.2).abs() <= 15.
                && !found.contains(&guid))
            .then_some((distance.to_bits(), guid, at))
        })
        .collect();
    nearby.sort_unstable_by_key(|&(distance, guid, _)| (distance, guid));
    nearby
        .into_iter()
        .find(|&(_, _, at)| visible(at))
        .map(|(_, guid, at)| (guid, at))
}

pub(crate) fn command(ctx: &ReducerContext, caster: u64, actor: u64) {
    let units = ctx.db.game_world_entity();
    let Some(mut unit) = units
        .guid()
        .find(actor)
        .filter(|u| u.entry == 4781 && !u.dead)
    else {
        return;
    };
    let Some(mut row) = ctx.db.game_snufflenose().actor().find(actor) else {
        return;
    };
    if units
        .guid()
        .find(caster)
        .is_none_or(|u| u.target_guid != actor)
    {
        crate::native::pet::bad_targets(ctx, unit.owner_guid, 8283);
        return;
    }
    if let Some(speaker) = units.guid().find(actor) {
        dialogue::say_to(ctx, speaker, 1591, caster);
    }
    if ctx.db.game_snufflenose_pause().actor().delete(actor) || row.target.is_some() {
        if row.target.take().is_some() {
            crate::creatures::leg::stop(ctx, &mut unit);
            unit.update(ctx);
            ctx.db.game_snufflenose().actor().update(row);
        }
        eventai::mobility::set_guardian_stay(ctx, actor, false);
        return;
    }
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(TUBER)
        .is_none_or(|t| t.flags & INTERACT_COND == 0)
    {
        return;
    }
    let from = crate::world::position(ctx, &unit).point();
    let owner = units.guid().find(unit.owner_guid);
    let eye = crate::world::position(ctx, owner.as_ref().unwrap_or(&unit)).point();
    let candidates = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((TUBER, unit.map_id, row.instance))
        .map(|go| (go.guid, (go.x, go.y, go.z), go.despawned));
    let Some((guid, at)) = nearest(from, eye.2, &row.found, candidates, |at| {
        crate::nav::has_los(ctx, unit.map_id, row.instance, at, eye)
    }) else {
        return;
    };
    say(ctx, actor, 1592);
    let radius = 0.389 + 0.5 + crate::combat::reach::bounding_radius(ctx, &unit);
    let (dx, dy) = (from.0 - at.0, from.1 - at.1);
    let distance = dx.hypot(dy);
    if distance <= radius {
        crate::creatures::leg::stop(ctx, &mut unit);
        unit.update(ctx);
        reveal(ctx, row, guid);
        return;
    }
    let movement = ScriptedMove {
        to: (
            at.0 + dx * radius / distance,
            at.1 + dy * radius / distance,
            at.2,
        ),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    };
    if let Err(error) = movement.start(ctx, actor) {
        spacetimedb::log::warn!("Snufflenose movement: {error}");
        return;
    }
    if ctx
        .db
        .game_creature_spline()
        .guid()
        .find(actor)
        .is_some_and(|leg| leg.inform_point == Some(1))
    {
        row.target = Some(guid);
        ctx.db.game_snufflenose().actor().update(row);
        eventai::mobility::set_guardian_stay(ctx, actor, true);
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity) {
    let table = ctx.db.game_snufflenose();
    let Some(mut row) = table
        .actor()
        .find(unit.guid)
        .filter(|r| !unit.dead && r.instance == unit.instance_id)
    else {
        return;
    };
    let Some(guid) = row.target.take() else {
        return;
    };
    reveal(ctx, row, guid);
}

fn reveal(ctx: &ReducerContext, mut row: Snufflenose, guid: u64) {
    let actor = row.actor;
    if let Some(mut go) = ctx.db.game_gameobject().guid().find(guid).filter(|go| {
        go.template_entry == TUBER
            && go.instance_id == row.instance
            && go.map_id == razorfen_kraul::MAP
    }) {
        if go.despawned {
            let spawn = crate::gameobject::spawn_guid_of(ctx, &go);
            match crate::gameobject::summon_from_relay(ctx, (go.map_id, row.instance), spawn, 180) {
                Ok(()) => row.found.push(guid),
                Err(error) => spacetimedb::log::warn!("Blueleaf Tuber: {error}"),
            }
        } else {
            // Another gopher arrived during the walk. Refresh without resetting loot.
            go.respawn_at_micros = crate::time::now_micros(ctx) + 180_000_000;
            go.update(ctx);
            row.found.push(guid);
        }
    }
    ctx.db.game_snufflenose().actor().update(row);
    pause(ctx, actor, 5);
}

#[test]
fn snufflenose_checks_visibility_and_height_from_owner_but_distance_from_gopher() {
    let candidates = [
        (1, (1., 0., 0.), false),
        (2, (2., 0., 0.), true),
        (3, (3., 0., 0.), true),
        (4, (4., 0., -0.1), true),
        (5, (60., 0., 0.), true),
        (6, (60.01, 0., 0.), true),
    ];
    let search = |found: &[u64]| {
        nearest((0., 0., 0.), 15., found, candidates.into_iter(), |p| {
            p.0 != 3.
        })
    };
    assert_eq!(search(&[]), Some((2, (2., 0., 0.))));
    assert_eq!(search(&[2]), Some((5, (60., 0., 0.))));
    assert_eq!(search(&[2, 5]), None);
    assert_eq!(visible_flags(TUBER, 0x14), 0x10);
    assert_eq!(visible_flags(20921, 0x14), 0x14);
}
