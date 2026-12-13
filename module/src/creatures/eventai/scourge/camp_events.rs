use super::*;
use crate::creatures::{
    current_life_seq, eventai::RelayFlagOperation, presentation::apply_relay_unit_flags,
};
use crate::game_gameobject;
use spacetimedb::{reducer, table, ScheduleAt, Table, TimeDuration};

const CULTIST: u32 = 16230;
const SHADOW: u32 = 16143;
const IMMUNE_TO_PLAYER: u32 = 0x100;
const RUNE: u32 = 22484;
const RARES: [u32; 3] = [16379, 14697, 16380];
const MINIONS: [u32; 3] = [16298, 16141, 16299];

#[table(accessor = game_scourge_action, scheduled(scourge_action))]
pub struct ScourgeAction {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub guid: u64,
    pub life: u64,
    pub cultists: bool,
}

crate::outside_table_catalog!(game_scourge_action);

fn schedule(ctx: &ReducerContext, guid: u64, seconds: i64, cultists: bool) {
    let at = crate::time::now(ctx) + TimeDuration::from_micros(seconds * 1_000_000);
    ctx.db.game_scourge_action().insert(ScourgeAction {
        id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        guid,
        life: current_life_seq(ctx, guid),
        cultists,
    });
}

pub(in crate::creatures::eventai) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if matches!(unit.entry, SHARD | DAMAGED | NECROPOLIS | 16386 | 16398) {
        let _ = mobility::set_active_object(ctx, unit.guid, true);
    }
    let delay = match unit.entry {
        16306 | 16336 | 16338 => 2,
        CULTIST => 1,
        SHADOW => 5,
        DAMAGED => {
            schedule(ctx, unit.guid, 0, true);
            0
        }
        _ => return,
    };
    schedule(ctx, unit.guid, delay, false);
}

fn hour(unit: &WorldEntity) -> SummonLocation {
    SummonLocation {
        x: unit.x,
        y: unit.y,
        z: unit.z,
        orientation: unit.orientation,
        lifetime_ms: 3_600_000,
        despawn: mobility::SummonDespawn::TimedOrDead,
    }
}

pub(in crate::creatures::eventai) fn disrupt(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    invoker: u64,
) {
    let Some(player) = ctx.db.game_world_entity().guid().find(invoker).filter(|p| {
        p.is_player()
            && !p.dead
            && crate::helpers::in_same_partition(p, unit.map_id, unit.instance_id)
    }) else {
        return;
    };
    if crate::items::item_count(ctx, player.guid, RUNE) < 8 {
        return;
    }
    let mut location = hour(unit);
    location.orientation = (player.y - unit.y).atan2(player.x - unit.x);
    if let Ok(guid) = mobility::place_temporary_summon(ctx, &player, SHADOW, location) {
        if crate::items::remove_items(ctx, player.guid, RUNE, 8).is_err() {
            crate::creatures::despawn_creature_entity(ctx, guid);
            return;
        }
        let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_PLAYER, RelayFlagOperation::Add);
        if let Some(shadow) = ctx.db.game_world_entity().guid().find(guid) {
            let _ = spell::cast_triggered(ctx, guid, 10389, shadow.level as u8, guid);
        }
    }
    crate::combat::force_creature_death(ctx, unit.guid);
}

fn awaken(ctx: &ReducerContext, unit: &WorldEntity) {
    use mobility::game_creature_ai_summon_origin;
    let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_PLAYER, RelayFlagOperation::Remove);
    let Some(player) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
        .and_then(|o| ctx.db.game_world_entity().guid().find(o.summoner_guid))
        .filter(|p| {
            p.is_player()
                && !p.dead
                && crate::helpers::in_same_partition(p, unit.map_id, unit.instance_id)
        })
    else {
        return;
    };
    if crate::nav::has_los(
        ctx,
        unit.map_id,
        unit.instance_id,
        crate::world::position(ctx, unit).point(),
        crate::world::position(ctx, &player).point(),
    ) {
        mobility::engage_summon(ctx, unit.guid, player.guid);
    }
}

fn minion_pair(spawner: u32, rare: bool) -> Option<[u32; 2]> {
    let [ghost, ghoul, skeleton] = if rare { RARES } else { MINIONS };
    match spawner {
        16306 => Some([ghost, ghoul]),
        16336 => Some([ghost, skeleton]),
        16338 => Some([ghoul, skeleton]),
        _ => None,
    }
}

fn spawn_minion(ctx: &ReducerContext, unit: &WorldEntity) {
    // UncommonMinionspawner counts corpses as well as living rares.
    let rare = ctx.rng().gen_range(1..=217) == 1
        && !crate::helpers::area_candidates(
            ctx,
            unit.map_id,
            unit.instance_id,
            unit.x,
            unit.y,
            100.,
        )
        .into_iter()
        .any(|other| {
            !other.is_player()
                && RARES.contains(&other.entry)
                && crate::world::distance_sq(ctx, unit, &other) <= 10000.
        });
    if let Some(pair) = minion_pair(unit.entry, rare) {
        let entry = pair[ctx.rng().gen_range(0..2)];
        if mobility::place_temporary_summon(ctx, unit, entry, hour(unit)).is_ok() {
            let _ = spell::cast_triggered(ctx, unit.guid, 28234, unit.level as u8, unit.guid);
        }
    }
}

fn cultists(ctx: &ReducerContext, mut unit: WorldEntity) {
    unit.health = unit.max_health;
    let unit = unit.update(ctx);
    for guid in nearby(ctx, &unit, SHADOW, 200) {
        if !crate::combat::is_engaged(ctx, guid) {
            crate::creatures::despawn_creature_entity(ctx, guid);
        }
    }
    hide_objects(ctx, &unit, &[181142], 10);
    let circle = relay::objects_in_range(
        ctx,
        (unit.map_id, unit.instance_id),
        relay::SearchCenter::unit(ctx, &unit),
        relay::RelayNearby {
            entry: 181136,
            radius_yd: 1,
        },
    );
    let Some(circle) = circle
        .first()
        .and_then(|&guid| ctx.db.game_gameobject().guid().find(guid))
    else {
        return;
    };
    for i in 0..4 {
        let angle = circle.orientation + i as f32 * std::f32::consts::FRAC_PI_2;
        let x = circle.x + 6.95 * angle.cos();
        let y = circle.y + 6.75 * angle.sin();
        let z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, circle.z + 5.);
        let location = SummonLocation {
            x,
            y,
            z,
            orientation: angle - std::f32::consts::PI,
            ..hour(&unit)
        };
        if let Ok(guid) = mobility::place_temporary_summon(ctx, &unit, CULTIST, location) {
            for id in [28132, 28234] {
                let _ = spell::cast_triggered(ctx, guid, id, unit.level as u8, guid);
            }
        }
    }
    schedule(ctx, unit.guid, 3600, true);
}

#[reducer]
pub fn scourge_action(ctx: &ReducerContext, row: ScourgeAction) {
    if !crate::time::scheduler_authorized(ctx) || current_life_seq(ctx, row.guid) != row.life {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.guid)
        .filter(|u| !u.dead && !u.is_player())
    else {
        return;
    };
    match unit.entry {
        SHADOW => awaken(ctx, &unit),
        CULTIST => {
            if let Some(shard) = nearby(ctx, &unit, DAMAGED, 15)
                .first()
                .and_then(|&guid| ctx.db.game_world_entity().guid().find(guid))
            {
                spell::cast::resolve::apply_script_auras(ctx, 28078, shard.guid, &shard, false);
            }
        }
        DAMAGED if row.cultists => cultists(ctx, unit),
        SHARD | DAMAGED => finders(ctx, &unit),
        _ => spawn_minion(ctx, &unit),
    }
}

pub(super) fn start(ctx: &ReducerContext, guid: u64) {
    schedule(ctx, guid, 0, false);
}

fn finders(ctx: &ReducerContext, unit: &WorldEntity) {
    let candidates = nearby(ctx, unit, 16356, 60);
    if candidates.is_empty() {
        // All finders can be waiting for their respawn at once.
        schedule(ctx, unit.guid, 5, false);
        return;
    }
    let mut left = ctx.rng().gen_range(1..=3);
    // Gather the occupied positions once per camp instead of searching the same
    // cells for each of up to 28 finder placements.
    let minions: Vec<_> =
        crate::helpers::area_candidates(ctx, unit.map_id, unit.instance_id, unit.x, unit.y, 70.)
            .into_iter()
            .filter(|m| {
                !m.is_player()
                    && !m.dead
                    && (MINIONS.contains(&m.entry) || RARES.contains(&m.entry))
            })
            .collect();
    for guid in candidates {
        let Some(finder) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        if minions
            .iter()
            .any(|m| crate::world::distance_sq(ctx, &finder, m) <= 25.)
        {
            continue;
        }
        if spell::cast_triggered(ctx, guid, 28203, finder.level as u8, unit.guid).is_err() {
            continue;
        }
        if let Some(mut spawn) = ctx.db.game_creature_spawn().guid().find(guid) {
            crate::creatures::despawn_creature_entity(ctx, guid);
            spawn.respawn_at = crate::time::now(ctx)
                + TimeDuration::from_micros(ctx.rng().gen_range(150i64..=200) * 1_000_000);
            ctx.db.game_creature_spawn().guid().update(spawn);
        }
        left -= 1;
        if left == 0 {
            break;
        }
    }
    schedule(ctx, unit.guid, 5, false);
}

pub(super) fn found(ctx: &ReducerContext, shard: &WorldEntity, caster: u64) {
    let Some(finder) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|f| !f.dead && !f.is_player() && f.entry == 16356)
    else {
        return;
    };
    // The three placeholder trap spells each have one summon effect.
    let entry = match phase(ctx, shard.guid) {
        1 => 16336, // 28186
        2 => 16306, // 27883
        3 => 16338, // 28187
        _ => return,
    };
    let location = SummonLocation {
        lifetime_ms: 10000,
        ..hour(&finder)
    };
    let _ = mobility::place_temporary_summon(ctx, &finder, entry, location);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_spawner_draws_only_its_two_families_in_both_rarity_bands() {
        for (id, normal, rare) in [
            (16306, [16298, 16141], [16379, 14697]),
            (16336, [16298, 16299], [16379, 16380]),
            (16338, [16141, 16299], [14697, 16380]),
        ] {
            assert_eq!(minion_pair(id, false), Some(normal));
            assert_eq!(minion_pair(id, true), Some(rare));
        }
        assert_eq!(minion_pair(16356, true), None);
    }
}
