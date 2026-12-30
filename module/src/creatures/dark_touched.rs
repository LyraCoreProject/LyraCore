//! vmangos d9173eca instance_naxxramas.cpp, mob_dark_touched_warriorAI.
use super::{leg, TickScope};
use crate::{
    combat::reach::bounding_radius,
    game_melee_attack, game_world_entity, helpers, modifiers, nav, spell,
    world::{self, Position},
    WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const MAP: u32 = 533;
const WARRIOR: u32 = 16156;
const STEED: u32 = 16067;
const RANGE: f32 = 100.0;

#[table(
    accessor = game_dark_touched,
    name = "volatile_game_dark_touched",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct DarkTouched {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub has_fled: bool,
}
crate::outside_table_catalog!(game_dark_touched);

impl DarkTouched {
    // UpdateAI spends the attempt before FleeToHorse checks auras or looks for a steed.
    fn attempt(&mut self, health: u32, max_health: u32, victim: Option<u64>) -> Option<u64> {
        let victim = victim?;
        if self.has_fled || u64::from(health) * 2 >= u64::from(max_health) {
            return None;
        }
        self.has_fled = true;
        Some(victim)
    }
}

fn warrior(unit: &WorldEntity) -> bool {
    unit.entry == WARRIOR
        && !unit.is_player()
        && !unit.dead
        && unit.map_id == MAP
        && unit.instance_id != 0
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if warrior(unit) {
        let rows = ctx.db.game_dark_touched();
        if rows.creature_guid().find(unit.guid).is_none() {
            rows.insert(DarkTouched {
                creature_guid: unit.guid,
                instance_id: unit.instance_id,
                has_fled: false,
            });
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_dark_touched().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == WARRIOR {
        forget(ctx, unit.guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == WARRIOR {
        forget(ctx, death.creature_guid);
    }
}

fn nearest_steed(
    from: Position,
    radius: f32,
    candidates: impl IntoIterator<Item = WorldEntity>,
    locate: impl Fn(&WorldEntity) -> (Position, f32),
) -> Option<Position> {
    candidates
        .into_iter()
        .filter(|u| u.entry == STEED && !u.dead && !u.is_player())
        .filter_map(|u| {
            let (at, other_radius) = locate(&u);
            let distance = from.dist_sq(&at).sqrt() - (radius + other_radius);
            (distance < RANGE).then_some((distance.max(0.0), u.guid, at))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, _, at)| at)
}

fn flee(ctx: &ReducerContext, mut unit: WorldEntity, victim: u64) {
    let guid = unit.guid;
    if spell::prevents_fleeing(ctx, guid) {
        return;
    }
    let from = world::position(ctx, &unit);
    let radius = bounding_radius(ctx, &unit);
    let nearby = helpers::area_candidates(
        ctx,
        MAP,
        unit.instance_id,
        from.x,
        from.y,
        RANGE + radius + lyracore_shared::spatial::GRID_CELL_SIZE,
    );
    let Some(to) = nearest_steed(
        from,
        radius,
        nearby.into_iter().map(std::rc::Rc::unwrap_or_clone),
        |u| (world::position(ctx, u), bounding_radius(ctx, u)),
    ) else {
        return;
    };
    let speed =
        modifiers::effective_move_speed(ctx, guid, modifiers::creature_run_speed(ctx, &unit));
    if speed <= 0.0 {
        return;
    }
    let route = nav::route_path(ctx, MAP, unit.instance_id, from.point(), to.point(), 0.0);
    let duration = |yards: f32| ((yards / speed * 1000.0).ceil() as u32).max(1);
    let course = if route.step.status == nav::RouteStatus::Complete && !route.points.is_empty() {
        let length = lyracore_shared::movement_path::length(from.point(), &route.points);
        leg::path_course(ctx, MAP, &route.points, duration(length), true)
    } else {
        leg::Course::straight(to.point(), duration(from.dist_sq(&to).sqrt()), true)
    };
    // A running distancing leg keeps chase from replacing the spline. Retain the melee victim.
    unit.target_guid = 0;
    leg::start(
        ctx,
        unit,
        course.backing_off_from(victim).held_until_landed(true),
    );
    if spell::is_casting_a_spell_movement_ends(ctx, guid) {
        spell::break_channel(ctx, guid);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_dark_touched();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|row| scope.owns(row.creature_guid, row.instance_id))
            .collect(),
    };
    for mut row in active.into_iter().filter(|row| !row.has_fled) {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| warrior(u) && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .filter(|v| !v.dead && v.map_id == MAP && v.instance_id == unit.instance_id)
            .map(|v| v.guid);
        if let Some(victim) = row.attempt(unit.health, unit.max_health, victim) {
            rows.creature_guid().update(row);
            flee(ctx, unit, victim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_tick_below_half_with_a_victim_attempts_to_flee() {
        let mut row = DarkTouched {
            creature_guid: 1,
            instance_id: 2,
            has_fled: false,
        };
        assert_eq!(row.attempt(50, 100, Some(7)), None);
        assert_eq!(row.attempt(49, 100, None), None);
        assert_eq!(row.attempt(50, 101, Some(7)), Some(7));
        assert_eq!(row.attempt(1, 101, Some(7)), None);
    }

    #[test]
    fn nearest_living_steed_uses_three_dimensions_and_both_model_radii() {
        let steed = |guid, x, z| {
            let mut unit = WorldEntity::blank(guid, MAP, 2, [x, 0., z, 0.]);
            unit.entry = STEED;
            unit
        };
        let from = Position::stored(&steed(1, 0., 0.));
        let mut dead = steed(2, 1., 0.);
        dead.dead = true;
        let mut other = steed(3, 2., 0.);
        other.entry = WARRIOR;
        let locate = |u: &WorldEntity| (Position::stored(u), 0.75);
        let horses = [dead, other, steed(4, 0., 100.9), steed(5, 100.8, 0.)];
        assert_eq!(nearest_steed(from, 0.25, horses, locate).unwrap().x, 100.8);
        assert_eq!(
            nearest_steed(from, 0.25, [steed(6, 101., 0.)], locate),
            None
        );
    }
}
