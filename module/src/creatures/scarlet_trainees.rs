//! Herod's two columns in boss_herod.cpp. Only the first departure needs a clock.
//! Subsequent legs start from the point callback of the preceding spline.
use super::{
    eventai::mobility::SummonDespawn, leg::ScriptedMove, place_temporary_summon, SummonLocation,
    TickScope,
};
use crate::{encounter::dungeons::dialogue, game_world_entity, time, WorldEntity};
use lyracore_shared::constants::speeds;
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const HEROD: u32 = 3975;
const TRAINEE: u32 = 6575;
const MONASTERY: u32 = 189;
const COLUMN_SIZE: u8 = 10;

#[table(
    accessor = game_scarlet_trainee,
    name = "volatile_game_scarlet_trainee",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct ScarletTrainee {
    #[primary_key]
    pub guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub staged_at: Option<u32>,
}
crate::outside_table_catalog!(game_scarlet_trainee);

fn staging_point(ordinal: u8) -> u32 {
    if ordinal < COLUMN_SIZE {
        0
    } else {
        100
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != HEROD || death.instance_id == 0 {
        return;
    }
    let Some(herod) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(|u| {
            u.entry == HEROD && u.map_id == MONASTERY && u.instance_id == death.instance_id
        })
    else {
        return;
    };
    let mut summoned = 0;
    for _ in 0..2 * COLUMN_SIZE {
        let location = SummonLocation {
            x: 1939.18,
            y: -431.58,
            z: 17.09,
            orientation: 6.22,
            despawn: SummonDespawn::TimedOrDead,
            lifetime_ms: 180_000,
        };
        let Ok(guid) = place_temporary_summon(ctx, &herod, TRAINEE, location) else {
            continue;
        };
        if summoned == 0 {
            dialogue::say_by_guid(ctx, guid, 2842);
        }
        ctx.db.game_scarlet_trainee().insert(ScarletTrainee {
            guid,
            instance_id: herod.instance_id,
            due_ms: time::now_ms(ctx) + ctx.rng().gen_range(1000..=6000u64),
            staged_at: None,
        });
        walk(ctx, guid, staging_point(summoned), None);
        summoned += 1;
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_scarlet_trainee().guid().delete(guid);
}

// The timer starts on summon. If it expires before MovementInform sets either
// group flag, vmangos consumes it without sending the trainee down the stairs.
fn departure(staged_at: Option<u32>) -> Option<u32> {
    match staged_at {
        Some(point @ (0 | 100)) => Some(point + 1),
        _ => None,
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let due: Vec<_> = ctx
        .db
        .game_scarlet_trainee()
        .by_due()
        .filter(..=time::now_ms(ctx))
        .filter(|row| scope.owns(row.guid, row.instance_id))
        .collect();
    for row in due {
        forget(ctx, row.guid);
        let Some(point) = departure(row.staged_at) else {
            continue;
        };
        if let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.guid)
            .filter(|u| {
                u.entry == TRAINEE
                    && u.map_id == MONASTERY
                    && u.instance_id == row.instance_id
                    && !u.dead
            })
        {
            walk(ctx, row.guid, point, Some(&unit));
        }
    }
}

fn next_point(point: u32) -> Option<u32> {
    match point {
        1..=6 | 101..=106 => Some(point + 1),
        7 | 107 => Some(116),
        _ => None,
    }
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != TRAINEE || unit.map_id != MONASTERY || unit.instance_id == 0 || unit.dead {
        return;
    }
    if matches!(point, 0 | 100) {
        let rows = ctx.db.game_scarlet_trainee();
        if let Some(mut row) = rows.guid().find(unit.guid) {
            row.staged_at = Some(point);
            rows.guid().update(row);
        }
    } else if let Some(next) = next_point(point) {
        walk(ctx, unit.guid, next, Some(unit));
    }
}

#[allow(clippy::excessive_precision)] // Preserve the source's MovePoint literals.
fn destination(point: u32) -> Option<(f32, f32, f32)> {
    Some(match point {
        0 | 101 => (1940.257080, -434.454315, 17.094456),
        100 => (1940.508301, -428.826080, 17.095098),
        1 => (1946.433594, -435.955109, 16.367277),
        2 => (1952.834717, -447.514130, 13.804327),
        102 => (1953.056763, -416.109863, 13.861217),
        3 => (1965.592041, -451.153778, 11.272284),
        103 => (1965.369629, -412.147949, 11.272387),
        4 => (1982.692749, -441.514343, 11.272284),
        104 => (1980.908081, -421.008026, 11.272387),
        5 => (1978.061890, -428.549500, 11.272232),
        105 => (1979.139038, -434.856934, 11.272370),
        6 => (1971.447144, -419.629272, 8.087179),
        106 => (1972.044800, -442.568573, 8.434578),
        7 => (1964.354004, -418.632904, 6.177466),
        107 => (1964.691162, -444.223022, 6.177622),
        116 => (1965.039795, -431.733856, 6.177539),
        _ => return None,
    })
}

fn travel_ms(point: u32, distance: f32) -> u32 {
    if matches!(point, 0 | 100) {
        return 0;
    }
    (distance * 1000.0 / (speeds::WALK * 2.20)).ceil() as u32
}

fn walk(ctx: &ReducerContext, guid: u64, point: u32, mover: Option<&WorldEntity>) {
    let Some(to) = destination(point) else { return };
    let distance = mover.map_or(0.0, |unit| {
        let from = crate::world::position(ctx, unit);
        (to.0 - from.x).hypot(to.1 - from.y).hypot(to.2 - from.z)
    });
    let movement = ScriptedMove {
        to,
        run: false,
        travel_ms: travel_ms(point, distance),
        pathfinding: true,
        inform_point: Some(point),
    };
    if let Err(error) = movement.start(ctx, guid) {
        spacetimedb::log::warn!("Scarlet Trainee {guid} point {point}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_only_releases_a_staged_trainee_at_the_faster_walk_rate() {
        assert_eq!(departure(None), None);
        for ordinal in 0..20 {
            let stage = staging_point(ordinal);
            assert_eq!(stage, if ordinal < 10 { 0 } else { 100 });
            assert_eq!(next_point(stage), None);
            assert_eq!(travel_ms(stage, 5.5), 0);
            let first = departure(Some(stage)).unwrap();
            assert_eq!(first, stage + 1);
            assert_eq!(travel_ms(first, 5.5), 1000);
        }
    }

    #[test]
    fn both_columns_follow_seven_points_then_stop_at_the_room_center() {
        assert_eq!(destination(101), destination(0));
        assert_ne!(destination(100), destination(0));
        for stage in [0, 100] {
            let mut next = departure(Some(stage));
            for point in stage + 1..=stage + 7 {
                assert_eq!(next, Some(point));
                assert!(destination(point).is_some());
                next = next_point(point);
            }
            assert_eq!(next, Some(116));
        }
        assert_eq!(destination(116), Some((1_965.039_8, -431.733_86, 6.177539)));
        assert_eq!(next_point(116), None);
    }
}
