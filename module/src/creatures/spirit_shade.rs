//! Lethon's Draw Spirit summons (vmangos boss_lethon.cpp).
use super::{
    cycle::{self, FollowTarget, Point},
    eventai::mobility::{self, game_creature_ai_summon_origin},
    TickScope,
};
use crate::{
    combat::reach::bounding_radius,
    game_world_entity,
    spell::CreatureSpellStartMode::Triggered,
    time,
    world::{self, Position},
    WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

pub(super) const ENTRY: u32 = 15261;
const LETHON: u32 = 14888;
const DARK_OFFERING: u32 = 24804;

#[table(
    accessor = game_spirit_shade,
    name = "volatile_game_spirit_shade",
    index(accessor = by_reveal, btree(columns = [reveal_at])),
)]
pub struct SpiritShade {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub lethon: u64,
    /// Zero while following. The row retires when the shade casts.
    pub reveal_at: u64,
}
crate::outside_table_catalog!(game_spirit_shade);

// Before entity insertion so the initial AOI grant sees VISIBILITY_OFF.
pub(super) fn prepare(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != ENTRY {
        return;
    }
    let lethon = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
        .map_or(0, |origin| origin.summoner_guid);
    ctx.db.game_spirit_shade().insert(SpiritShade {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        lethon,
        reveal_at: time::now_ms(ctx) + 2500,
    });
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_spirit_shade().creature_guid().delete(guid);
}

pub(crate) fn may_hide(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY
}

pub(crate) fn hidden(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    may_hide(unit)
        && ctx
            .db
            .game_spirit_shade()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|row| row.reveal_at != 0)
}

fn leader(ctx: &ReducerContext, shade: &WorldEntity, guid: u64) -> Option<WorldEntity> {
    ctx.db.game_world_entity().guid().find(guid).filter(|boss| {
        boss.entry == LETHON
            && crate::helpers::in_same_partition(boss, shade.map_id, shade.instance_id)
    })
}

fn destination(boss: Position, radii: f32) -> Point {
    // MoveFollow(0, 0) places the follower at the model edge along the leader's heading.
    cycle::formation_slot(
        Point {
            x: boss.x,
            y: boss.y,
            z: boss.z,
        },
        boss.orientation,
        radii,
        0.0,
    )
}

pub(super) fn following(ctx: &ReducerContext, shade: &WorldEntity) -> Option<FollowTarget> {
    if shade.entry != ENTRY {
        return None;
    }
    let row = ctx
        .db
        .game_spirit_shade()
        .creature_guid()
        .find(shade.guid)?;
    if row.reveal_at != 0 {
        return None;
    }
    let boss = leader(ctx, shade, row.lethon)?;
    let radii = bounding_radius(ctx, shade) + bounding_radius(ctx, &boss);
    Some(FollowTarget::Escort(destination(
        world::position(ctx, &boss),
        radii,
    )))
}

fn ready(shade: Position, boss: Position, radii: f32) -> bool {
    shade.dist_sq(&boss) < (5.0 + radii).powi(2)
}

pub(super) const FOLLOW_END: u32 = 24804;

fn final_leg(to: (f32, f32), aim: Point) -> bool {
    // nav_step normalizes and rescales its final step, allowing float roundoff.
    let same = |a: f32, b: f32| (a - b).abs() <= f32::EPSILON * b.abs().max(1.0);
    same(to.0, aim.x) && same(to.1, aim.y)
}

pub(super) fn completes_follow(ctx: &ReducerContext, shade: &WorldEntity, to: (f32, f32)) -> bool {
    shade.entry == ENTRY
        && matches!(following(ctx,shade),Some(FollowTarget::Escort(aim)) if final_leg(to,aim))
}

pub(super) fn arrived(ctx: &ReducerContext, shade: &WorldEntity, point: u32) {
    if shade.entry != ENTRY || shade.dead || point != FOLLOW_END {
        return;
    }
    let Some(row) = ctx
        .db
        .game_spirit_shade()
        .creature_guid()
        .find(shade.guid)
        .filter(|r| r.reveal_at == 0)
    else {
        return;
    };
    forget(ctx, shade.guid);
    if let Some(boss) = leader(ctx, shade, row.lethon) {
        super::ahnqiraj::cast(ctx, shade, DARK_OFFERING, boss.guid, Triggered);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_spirit_shade();
    let due: Vec<_> = rows
        .by_reveal()
        .filter(1u64..=now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(shade) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| u.entry == ENTRY && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let Some(boss) = leader(ctx, &shade, row.lethon) else {
            super::despawn_creature_entity(ctx, guid);
            continue;
        };
        let radii = bounding_radius(ctx, &shade) + bounding_radius(ctx, &boss);
        let offer = ready(
            world::position(ctx, &shade),
            world::position(ctx, &boss),
            radii,
        );
        if offer {
            forget(ctx, guid);
        } else {
            row.reveal_at = 0;
            rows.creature_guid().update(row);
        }
        crate::aoi::refresh_entity(ctx, guid);
        if offer {
            super::ahnqiraj::cast(ctx, &shade, DARK_OFFERING, boss.guid, Triggered);
        }
    }
}

pub(super) fn hit(ctx: &ReducerContext, caster: u64, spell: u32) {
    if spell == DARK_OFFERING
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster)
            .is_some_and(|u| !u.is_player() && u.entry == ENTRY)
    {
        let _ = mobility::force_despawn(ctx, caster, 300);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_uses_three_dimensions_and_both_radii_with_a_strict_boundary() {
        let boss = Position {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let shade = Position {
            x: 6.0,
            z: 8.0,
            ..boss
        };
        assert!(!ready(shade, boss, 5.0));
        assert!(ready(shade, boss, 5.1));
    }

    #[test]
    fn crossing_five_yards_during_follow_is_not_movement_inform() {
        let boss = Position {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            orientation: 0.0,
        };
        let shade = Position { x: 7.0, ..boss };
        assert!(ready(shade, boss, 2.0));
        let aim = destination(boss, 2.0);
        assert!(!final_leg((shade.x, shade.y), aim));
    }

    #[test]
    fn only_the_final_follow_leg_requests_the_offering_callback() {
        let aim = Point {
            x: 3.,
            y: 2.,
            z: 3.,
        };
        assert!(!final_leg((3.05, 2.), aim));
        assert!(!final_leg((3., 2.01), aim));
        assert!(final_leg((3., 2.), aim));
    }
}
