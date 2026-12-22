//! npc_joseph_redpath, eastern_plaguelands.cpp at d9173eca.
//! Movement informs advance the walk independently of Pamela's reply timer.
use super::{
    eventai::{mobility, RelayFlagOperation},
    leg,
    presentation::apply_relay_npc_flags,
    regional_ai::nearest,
    rest, TickScope,
};
use crate::{
    combat::reach::bounding_radius, encounter::dungeons::dialogue, game_world_entity, quest, time,
    world, WorldEntity,
};
use lyracore_shared::constants::npc_flags;
use spacetimedb::{table, ReducerContext, Table};

pub(crate) const JOSEPH: u32 = 10936;
const PAMELA: u32 = 10926;
const BATTLE: u32 = 5721;
const BEG: u32 = 20;
const LINES: [(u32, u32, u64); 4] = [
    (PAMELA, 7401, 5000),
    (JOSEPH, 7398, 3000),
    (PAMELA, 7402, 4000),
    (JOSEPH, 7403, 0),
];

#[table(
    accessor = game_redpath_reunion,
    name = "volatile_game_redpath_reunion",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct RedpathReunion {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_redpath_reunion);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_redpath_reunion().creature_guid().delete(guid);
}

fn greeting(incomplete: bool, started: bool) -> (bool, bool) {
    (incomplete, incomplete && !started)
}

pub(crate) fn hello(ctx: &ReducerContext, player: u64, npc: &WorldEntity) {
    let rows = ctx.db.game_redpath_reunion();
    let (credit, start) = greeting(
        quest::quest_is_incomplete(ctx, player, BATTLE),
        rows.creature_guid().find(npc.guid).is_some(),
    );
    if credit {
        quest::credit_kill(ctx, player, JOSEPH, npc.guid);
        if let Some(actor) = ctx.db.game_world_entity().guid().find(npc.guid) {
            let _ = rest::play_emote(ctx, actor, BEG, 0);
        }
    }
    if start {
        rows.insert(RedpathReunion {
            creature_guid: npc.guid,
            instance_id: npc.instance_id,
            due_ms: time::now_ms(ctx) + 30000,
            step: 0,
        });
    }
}

fn walk(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    to: (f32, f32, f32),
    speed: f32,
    point: Option<u32>,
) {
    let at = world::position(ctx, unit);
    let length = (at.x - to.0).hypot(at.y - to.1).hypot(at.z - to.2);
    let _ = leg::ScriptedMove {
        to,
        run: speed == 4.,
        travel_ms: (length * 1000. / speed).max(1.) as u32,
        pathfinding: true,
        inform_point: point,
    }
    .start(ctx, unit.guid);
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != JOSEPH || unit.dead {
        return;
    }
    let rows = ctx.db.game_redpath_reunion();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    let now = time::now_ms(ctx);
    match (row.step, point) {
        (1, 0) => walk(ctx, unit, (1434.22, -3668.756, 76.671), 1.5, Some(1)),
        (1, 1) => {
            walk(ctx, unit, (1438.526, -3632.733, 78.268), 1.2, Some(2));
            if let Some(actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
                dialogue::say(ctx, actor, 7397);
            }
            row.due_ms = now + 3000;
        }
        (2, 2) => {
            if let Some(pamela) = nearest(ctx, unit, PAMELA, 150.) {
                let p = world::position(ctx, &pamela);
                let j = world::position(ctx, unit);
                let reach = 1. + bounding_radius(ctx, unit) + bounding_radius(ctx, &pamela);
                dialogue::say(ctx, pamela, 7400);
                walk(ctx, unit, contact(j, p, reach), 4., Some(3));
                row.due_ms = u64::MAX;
            } else {
                row.due_ms = now + 1;
            }
        }
        (2, 3) => {
            if let Some(mut pamela) = nearest(ctx, unit, PAMELA, 20.) {
                let Some(mut joseph) = ctx.db.game_world_entity().guid().find(unit.guid) else {
                    return;
                };
                let p = world::position(ctx, &pamela);
                let j = world::position(ctx, &joseph);
                leg::face(ctx, &mut joseph, (p.y - j.y).atan2(p.x - j.x));
                leg::face(ctx, &mut pamela, (j.y - p.y).atan2(j.x - p.x));
                joseph.update(ctx);
                pamela.update(ctx);
            }
            row.due_ms = now + 2000;
        }
        _ => return,
    }
    rows.creature_guid().update(row);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_redpath_reunion();
    let now = time::now_ms(ctx);
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.entry == JOSEPH && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        row.due_ms = u64::MAX;
        match row.step {
            0 => {
                let _ =
                    apply_relay_npc_flags(ctx, guid, npc_flags::GOSSIP, RelayFlagOperation::Remove);
                walk(ctx, &unit, (1431.501, -3684.229, 75.726), 1.5, Some(0));
            }
            1 => {
                if let Some(pamela) = nearest(ctx, &unit, PAMELA, 150.) {
                    walk(ctx, &pamela, (1450.733, -3599.974, 85.621), 4., None);
                    dialogue::say(ctx, pamela, 7399);
                }
            }
            step => {
                let (speaker, text, delay) = LINES[usize::from(step - 2)];
                if speaker == JOSEPH {
                    if let Some(actor) = ctx.db.game_world_entity().guid().find(guid) {
                        dialogue::say(ctx, actor, text);
                    }
                } else if let Some(pamela) = nearest(ctx, &unit, PAMELA, 150.) {
                    dialogue::say(ctx, pamela, text);
                }
                if delay == 0 {
                    let _ = apply_relay_npc_flags(
                        ctx,
                        guid,
                        npc_flags::GOSSIP,
                        RelayFlagOperation::Add,
                    );
                    let _ = mobility::force_despawn(ctx, guid, 6000);
                    if let Some(pamela) = nearest(ctx, &unit, PAMELA, 150.) {
                        let _ = mobility::force_despawn(ctx, pamela.guid, 4000);
                    }
                } else {
                    row.due_ms = now + delay;
                }
            }
        }
        row.step += 1;
        rows.creature_guid().update(row);
    }
}

#[test]
fn redpath_credits_each_incomplete_visitor_but_starts_one_reunion() {
    assert_eq!(greeting(false, false), (false, false));
    assert_eq!(greeting(true, false), (true, true));
    assert_eq!(greeting(true, true), (true, false));
    assert_eq!(
        LINES.map(|(_, text, delay)| (text, delay)),
        [(7401, 5000), (7398, 3000), (7402, 4000), (7403, 0)]
    );
}
fn contact(from: world::Position, to: world::Position, reach: f32) -> (f32, f32, f32) {
    let distance = (from.x - to.x).hypot(from.y - to.y);
    if distance <= reach {
        return from.point();
    }
    (
        to.x + (from.x - to.x) * reach / distance,
        to.y + (from.y - to.y) * reach / distance,
        to.z,
    )
}

#[test]
fn joseph_stops_a_yard_beyond_both_models_without_backtracking() {
    let p = world::Position {
        x: 3.,
        y: 2.,
        z: 1.,
        orientation: 0.,
    };
    let j = world::Position { x: 9., ..p };
    assert_eq!(contact(j, p, 2.), (5., 2., 1.));
    assert_eq!(contact(p, p, 2.), p.point());
}
