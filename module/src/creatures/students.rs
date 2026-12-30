//! Scholomance viewing room, vmangos boss_vectus.cpp, npc_scholomance_studentAI.
use lyracore_package_delta::packed_creature_spawn_guid;
use spacetimedb::{table, ReducerContext, Table};

use super::presentation::apply_relay_faction;
use crate::{
    combat::reach::bounding_radius, game_creature_spawn, game_world_entity, spell, world,
    CreatureSpawn, WorldEntity,
};

const MAP: u32 = 289;
const STUDENT: u32 = 10475;
const VECTUS: u32 = 10432;
const MARDUK: u32 = 10433;
const TRANSFORM: u32 = 18115;
const MONSTER: u32 = 16;
const BOSSES: [u64; 2] = [
    packed_creature_spawn_guid(VECTUS, 48805),
    packed_creature_spawn_guid(MARDUK, 48806),
];

// SpellHit survives aura loss and respawns. The formation itself is shared by all runs.
#[table(accessor = game_scholomance_viewing_room, name = "volatile_game_scholomance_viewing_room")]
pub struct ViewingRoom {
    #[primary_key]
    pub instance_id: u64,
    pub transformed: Vec<u64>,
    pub unlinked: bool,
}
crate::outside_table_catalog!(game_scholomance_viewing_room);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_scholomance_viewing_room()
        .instance_id()
        .delete(instance);
}

/// Whether its room can take the creature out of its group, which writes no row of the creature.
pub(crate) fn can_unlink(spawn: &CreatureSpawn) -> bool {
    spawn.map_id == MAP && spawn.instance_id != 0 && BOSSES.contains(&super::source_of(spawn))
}

pub(crate) fn unlinked(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    can_unlink(spawn)
        && ctx
            .db
            .game_scholomance_viewing_room()
            .instance_id()
            .find(spawn.instance_id)
            .is_some_and(|room| room.unlinked)
}

fn student(unit: &WorldEntity) -> bool {
    unit.entry == STUDENT && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

pub(super) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, spell_id: u32) {
    if spell_id != TRANSFORM || !student(unit) {
        return;
    }
    let rooms = ctx.db.game_scholomance_viewing_room();
    if let Some(mut room) = rooms.instance_id().find(unit.instance_id) {
        if !room.transformed.contains(&unit.guid) {
            room.transformed.push(unit.guid);
            rooms.instance_id().update(room);
        }
    } else {
        rooms.insert(ViewingRoom {
            instance_id: unit.instance_id,
            transformed: vec![unit.guid],
            unlinked: false,
        });
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if student(unit)
        && !unit.dead
        && ctx
            .db
            .game_scholomance_viewing_room()
            .instance_id()
            .find(unit.instance_id)
            .is_some_and(|room| room.transformed.contains(&unit.guid))
        && !spell::has_aura(ctx, unit.guid, TRANSFORM)
    {
        let _ = spell::cast_triggered(ctx, unit.guid, TRANSFORM, unit.level as u8, unit.guid);
    }
}

fn distance(squared: f32, radii: f32) -> Option<f32> {
    (squared < (100.0 + radii).powi(2)).then(|| (squared.sqrt() - radii).max(0.0))
}

// GetCreatureListWithEntryInGrid includes corpses and uses planar distance.
// FindNearestCreature checks living creatures in three dimensions.
fn nearby<'a>(
    ctx: &'a ReducerContext,
    origin: &WorldEntity,
    aggro: bool,
) -> impl Iterator<Item = (u32, f32, u64)> + 'a {
    let at = world::position(ctx, origin);
    let radius = bounding_radius(ctx, origin);
    crate::helpers::area_candidates(
        ctx,
        MAP,
        origin.instance_id,
        at.x,
        at.y,
        100.0 + radius + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter_map(move |u| {
        let planar = aggro && u.entry == STUDENT;
        if u.is_player()
            || !(u.entry == STUDENT || aggro && matches!(u.entry, MARDUK | VECTUS))
            || (!planar && (u.dead || u.health == 0))
        {
            return None;
        }
        let pos = world::position(ctx, &u);
        let squared = if planar {
            at.dist_2d_sq(&pos)
        } else {
            at.dist_sq(&pos)
        };
        Some((
            u.entry,
            distance(squared, radius + bounding_radius(ctx, &u))?,
            u.guid,
        ))
    })
}

fn hostile_targets(units: impl Iterator<Item = (u32, f32, u64)>) -> Vec<u64> {
    let mut targets = Vec::new();
    let mut bosses = [None, None];
    for (entry, dist, guid) in units {
        let slot = match entry {
            STUDENT => {
                targets.push(guid);
                continue;
            }
            VECTUS => &mut bosses[0],
            MARDUK => &mut bosses[1],
            _ => continue,
        };
        if slot.is_none_or(|previous| (dist, guid) < previous) {
            *slot = Some((dist, guid));
        }
    }
    targets.extend(bosses.into_iter().flatten().map(|(_, guid)| guid));
    targets
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if student(unit) {
        for guid in hostile_targets(nearby(ctx, unit, true)) {
            let _ = apply_relay_faction(ctx, guid, MONSTER, false);
        }
    }
}

impl ViewingRoom {
    fn should_unlink(
        &self,
        victim: u64,
        mut survivors: impl Iterator<Item = u64>,
        leaders: impl FnOnce() -> [Option<u64>; 2],
    ) -> bool {
        !self.unlinked
            && self.transformed.contains(&victim)
            && !survivors.any(|guid| guid != victim)
            && matches!(leaders(), [Some(a), Some(b)] if a == b)
    }
}

fn group_leaders(ctx: &ReducerContext, instance: u64) -> [Option<u64>; 2] {
    let leader = |source: u64| {
        let boss = ctx
            .db
            .game_creature_spawn()
            .by_source_guid()
            .filter(source)
            .find(|s| s.instance_id == instance && s.map_id == MAP)?;
        ctx.db.game_world_entity().guid().find(boss.guid)?;
        Some(super::patrol::slot(ctx, boss.guid)?.leader_guid)
    };
    BOSSES.map(leader)
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != STUDENT || death.instance_id == 0 {
        return;
    }
    let rooms = ctx.db.game_scholomance_viewing_room();
    let Some(mut room) = rooms.instance_id().find(death.instance_id) else {
        return;
    };
    if !room.transformed.contains(&death.creature_guid) {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(student)
    else {
        return;
    };
    if room.should_unlink(
        unit.guid,
        nearby(ctx, &unit, false).map(|(_, _, guid)| guid),
        || group_leaders(ctx, death.instance_id),
    ) {
        room.unlinked = true;
        rooms.instance_id().update(room);
    }
    // Let normal decay preserve the spawn's already armed respawn time.
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(unit.guid) {
        spawn.despawn_at = crate::time::now(ctx);
        spawns.guid().update(spawn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggro_includes_all_students_but_only_the_nearest_of_each_boss() {
        assert_eq!(distance(101.0_f32.powi(2), 1.0), None);
        assert_eq!(distance(100.0_f32.powi(2), 1.0), Some(99.0));
        let targets = hostile_targets(
            [
                (STUDENT, 0., 1),
                (STUDENT, 99., 2),
                (MARDUK, 8., 3),
                (VECTUS, 6., 4),
                (VECTUS, 2., 5),
                (MARDUK, 9., 6),
                (10480, 1., 7),
            ]
            .into_iter(),
        );
        assert_eq!(targets, [1, 2, 5, 3]);
    }

    #[test]
    fn only_a_transformed_last_death_breaks_an_existing_shared_group() {
        let room = ViewingRoom {
            instance_id: 1,
            transformed: vec![11],
            unlinked: false,
        };
        let together = || [Some(1), Some(1)];
        assert!(!room.should_unlink(12, std::iter::empty(), together));
        assert!(!room.should_unlink(11, [12].into_iter(), together));
        assert!(!room.should_unlink(11, std::iter::empty(), || [None, None]));
        assert!(!room.should_unlink(11, std::iter::empty(), || [Some(1), Some(2)]));
        assert!(room.should_unlink(11, [11].into_iter(), together));
    }
}
