//! boss_noth.cpp, BlinkAndRepeatEvent. The four spells use destination targets 47–50.
use super::*;
use crate::creatures::{cycle, leg};
use std::f32::consts::{FRAC_PI_2, PI};

pub(super) const BOSS: u32 = 15954;

pub(super) fn interval(roll: u32) -> u64 {
    u64::from(30 + roll % 11) * 1000
}

fn spells(roll: u32) -> [u32; 2] {
    [29212, 29208 + roll % 4]
}

fn offset(id: u32) -> Option<f32> {
    match id {
        29208 => Some(0.),
        29209 => Some(PI),
        29210 => Some(FRAC_PI_2),
        29211 => Some(-FRAC_PI_2),
        _ => None,
    }
}

pub(crate) fn blink(ctx: &ReducerContext, caster: u64, id: u32, radius: f32) -> bool {
    let Some(turn) = offset(id) else { return false };
    let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|u| u.entry == BOSS && u.map_id == 533)
    else {
        return false;
    };
    let from = world::position(ctx, &unit);
    let (sin, cos) = (from.orientation + turn).sin_cos();
    let end = |r| (from.x + cos * r, from.y + sin * r, from.z);
    let (x, y, z) = end(radius);
    let mut distance = crate::vmap::collision_ray(
        ctx,
        unit.map_id,
        unit.instance_id,
        [from.x, from.y, from.z],
        [x, y, z],
    )
    .map_or(radius, |hit| (hit[0] - from.x).hypot(hit[1] - from.y) - 1.);
    while distance > 0. {
        let to = end(distance);
        if crate::nav::has_los(ctx, unit.map_id, unit.instance_id, from.point(), to) {
            unit.place(to.0, to.1, to.2, world::MoveClock::Unchanged)
                .unexplored();
            unit.turn(from.orientation);
            unit.leg_ends_ms = 0;
            let unit = unit.update(ctx);
            leg::park_facing(ctx, &unit, from.orientation);
            crate::aoi::refresh_entity(ctx, caster);
            break;
        }
        distance -= 2.;
    }
    true
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    unit: &WorldEntity,
    now: u64,
) {
    if now < row.due_ms {
        return;
    }
    for id in spells(ctx.random()) {
        cast(
            ctx,
            unit,
            id,
            unit.guid,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
    crate::threat::scale_all_threat(
        ctx,
        crate::threat::ScaleAllThreat {
            creature_guid: unit.guid,
            percent: -100,
        },
    );
    let attackers: Vec<_> = crate::threat::ranked(ctx, unit.guid)
        .into_iter()
        .filter_map(|(guid, _)| ctx.db.game_world_entity().guid().find(guid))
        .filter(|u| !u.dead && !combat::is_totem(ctx, u))
        .collect();
    if !attackers.is_empty() {
        let guid = attackers[ctx.random::<u32>() as usize % attackers.len()].guid;
        cycle::direct_attack(ctx, unit.guid, guid);
    }
    row.due_ms = now + interval(ctx.random());
    let rows = ctx.db.game_creature_reaction();
    if rows.creature_guid().find(unit.guid).is_some() {
        rows.creature_guid().update(row);
    }
}

#[test]
fn noth_cripples_before_each_directional_blink_every_thirty_to_forty_seconds() {
    for (roll, turn) in [0., PI, FRAC_PI_2, -FRAC_PI_2].into_iter().enumerate() {
        let [cripple, blink] = spells(roll as u32);
        assert_eq!(cripple, 29212);
        assert_eq!(offset(blink), Some(turn));
    }
    assert_eq!(offset(1953), None);
    assert_eq!(interval(0), 30000);
    assert_eq!(interval(10), 40000);
    assert_eq!(interval(11), 30000);
}
