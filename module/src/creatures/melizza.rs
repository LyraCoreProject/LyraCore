//! Get Me Out of Here! (desolace.cpp, npc_melizza_brimbuzzle).
use super::{
    eventai::{mobility::SummonDespawn, scourge},
    grark::Pause,
    ignatz::{self, IgnatzEscort, Route},
    leg, presentation, SummonLocation,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_creature_template, game_gameobject,
    game_gameobject_template, game_world_entity, world, WorldEntity,
};
use spacetimedb::{rand::Rng, ReducerContext};

pub(super) const ENTRY: u32 = 12277;
const QUEST: u32 = 6132;
const CAGE: u32 = 177706;
const HORNIZ: u32 = 6019;

// script_waypoint starts at 1, so the incremented row.next is the point just reached.
const PATH: Route = &[
    ((-1154.87, 2708.16, 111.123), 1000),
    ((-1162.62, 2712.86, 111.549), 0),
    ((-1183.37, 2709.45, 111.601), 0),
    ((-1245.09, 2676.43, 111.572), 0),
    ((-1260.54, 2672.48, 111.55), 0),
    ((-1272.71, 2666.38, 111.555), 0),
    ((-1342.95, 2580.82, 111.557), 0),
    ((-1362.24, 2561.74, 110.848), 0),
    ((-1376.56, 2514.06, 95.6146), 0),
    ((-1379.06, 2510.88, 93.3256), 0),
    ((-1383.14, 2489.17, 89.009), 0),
    ((-1395.34, 2426.15, 88.6607), 0),
    ((-1366.23, 2317.17, 91.8086), 0),
    ((-1353.81, 2213.52, 90.726), 0),
    ((-1354.19, 2208.28, 88.7386), 0),
    ((-1354.59, 2193.77, 77.6702), 0),
    ((-1367.62, 2160.64, 67.1482), 0),
    ((-1379.44, 2132.77, 64.1326), 0),
    ((-1404.81, 2088.68, 61.8162), 0),
    ((-1417.15, 2082.65, 62.4112), 0),
    ((-1423.28, 2074.19, 62.2046), 0),
    ((-1432.99, 2070.56, 61.7811), 0),
    ((-1469.27, 2078.68, 63.1141), 0),
    ((-1507.21, 2115.12, 62.3578), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    // Faction changes only after she leaves the cage.
    (entry == ENTRY && quest == QUEST).then_some((PATH, 0))
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    entry == ENTRY && next >= 12
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity) {
    let cages =
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((CAGE, unit.map_id, unit.instance_id));
    let at = world::position(ctx, unit);
    if let Some(cage) = crate::gameobject::nearest_object(cages, [at.x, at.y, at.z], 5.) {
        if let Some(template) = ctx.db.game_gameobject_template().entry().find(CAGE) {
            crate::gameobject::use_door_or_button(ctx, cage, &template);
        }
    }
}

type Spawn = (u32, (f32, f32, f32), f32);

fn wave(point: u8) -> &'static [Spawn] {
    const FIRST: Spawn = (4659, (-1291.492, 2644.65, 111.556), 7.);
    const SECOND: Spawn = (4659, (-1306.73, 2675.163, 111.561), 7.);
    const CENTER: (f32, f32, f32) = (-1393.194, 2429.465, 88.689);
    const BONEPAW: Spawn = (4660, CENTER, 10.);
    const WRANGLER: Spawn = (4655, CENTER, 10.);
    match point {
        4 => &[FIRST, FIRST, SECOND, SECOND],
        9 => &[BONEPAW, WRANGLER, BONEPAW, WRANGLER, BONEPAW, WRANGLER],
        _ => &[],
    }
}

fn summon(ctx: &ReducerContext, unit: &WorldEntity, (entry, center, radius): Spawn) -> Option<u64> {
    let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
    let distance = ctx.rng().gen_range(0.0..radius);
    let x = center.0 + distance * angle.cos();
    let y = center.1 + distance * angle.sin();
    let (x, y, z) = if crate::nav::walkable(ctx, unit.map_id, x, y) == Some(false) {
        center
    } else {
        (
            x,
            y,
            crate::terrain::ground_z(ctx, unit.map_id, x, y).unwrap_or(center.2),
        )
    };
    let at = SummonLocation {
        x,
        y,
        z,
        orientation: 0.,
        lifetime_ms: 25_000,
        despawn: SummonDespawn::TimedOrDead,
    };
    match super::place_temporary_summon(ctx, unit, entry, at) {
        Ok(guid) => Some(guid),
        Err(error) => {
            spacetimedb::log::warn!("Melizza ambush {entry}: {error}");
            None
        }
    }
}

// These summons wait ahead without AttackStart. The normal sight scan only
// considers players and pets, so check Melizza as she walks into each wave.
fn check_sight(ctx: &ReducerContext, unit: &WorldEntity, summons: &mut Vec<u64>) {
    let at = world::position(ctx, unit);
    summons.retain(|&guid| {
        let Some(attacker) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|a| !a.dead)
        else {
            return false;
        };
        if attacker.in_combat() {
            return true;
        }
        let Some(template) = ctx.db.game_creature_template().entry().find(attacker.entry) else {
            return false;
        };
        if !template.attacks_on_sight()
            || template.traits & lyracore_shared::constants::creature_traits::NO_PROXIMITY != 0
        {
            return false;
        }
        let eye = world::position(ctx, &attacker);
        let radius =
            super::aggro_radius(attacker.level, unit.level, template.detection_range(), 0.);
        if eye.dist_sq(&at) <= radius * radius
            && combat::is_hostile_target(ctx, &attacker, unit)
            && crate::nav::has_los(ctx, unit.map_id, unit.instance_id, eye.point(), at.point())
        {
            combat::arm_creature_engagement(ctx, guid, unit.guid, false);
        }
        true
    });
}

fn local(ctx: &ReducerContext, unit: &WorldEntity, guid: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|t| crate::helpers::in_same_partition(t, unit.map_id, unit.instance_id))
}

pub(super) fn face(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if let Some(target) = local(ctx, unit, target) {
        let at = world::position(ctx, &target);
        let Some(mut mover) = ctx.db.game_world_entity().guid().find(unit.guid) else {
            return;
        };
        leg::stop_facing(ctx, &mut mover, (at.x, at.y));
        mover.update(ctx);
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort) {
    match row.next {
        1 => {
            if local(ctx, unit, row.player).is_some() {
                ignatz::say_to(ctx, unit.guid, 7540, row.player);
            }
            let _ = presentation::apply_relay_faction(ctx, unit.guid, 113, false);
        }
        4 | 9 => {
            row.summons = Some(
                wave(row.next)
                    .iter()
                    .filter_map(|&spawn| summon(ctx, unit, spawn))
                    .collect(),
            );
        }
        12 => face(ctx, unit, row.player),
        _ => {}
    }
}

// Step 6 leaves its 2 s timer frozen until point 19 restarts dialogue at step 0.
fn dialogue_at(point: u8, before: u64, elapsed: u64) -> (&'static [(u64, u32)], u64) {
    let (lines, end): (&[(u64, u32)], u64) = match point {
        12 => (&[(200, 7544)], 200),
        19 => (&[(2000, 7550), (6000, 7551), (11000, 7552)], 15000),
        _ => return (&[], 0),
    };
    if before >= end {
        return (&[], 0);
    }
    let start = lines.partition_point(|&(at, _)| at <= before);
    let stop = lines.partition_point(|&(at, _)| at <= elapsed);
    let next = lines.get(stop).map_or(end, |line| line.0);
    (&lines[start..stop], next.saturating_sub(elapsed).max(1))
}

pub(super) fn pause(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    delta: u64,
) -> Pause {
    if let Some(summons) = &mut row.summons {
        check_sight(ctx, unit, summons);
        if summons.is_empty() {
            row.summons = None;
        }
    }
    let elapsed = row.elapsed_ms + delta;
    let (lines, wait) = dialogue_at(row.next, row.elapsed_ms, elapsed);
    if wait == 0 {
        return Pause::Walking;
    }
    row.elapsed_ms = elapsed;
    for &(_, text) in lines {
        if text == 7544 {
            if local(ctx, unit, row.player).is_some() {
                ignatz::say_to(ctx, unit.guid, text, row.player);
                crate::quest::group_event_happened(ctx, row.player, unit, QUEST);
            }
            presentation::restore_faction(ctx, unit.guid);
        } else {
            if text == 7550 {
                if let Some(&horniz) = scourge::nearby(ctx, unit, HORNIZ, 30).first() {
                    face(ctx, unit, horniz);
                }
            }
            dialogue::say_by_guid(ctx, unit.guid, text);
        }
    }
    Pause::Wait(wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn melizza_starts_in_her_own_faction_and_runs_after_credit() {
        assert!(route(ENTRY, 6131).is_none());
        assert!(route(HORNIZ, QUEST).is_none());
        let (path, faction) = route(12277, 6132).unwrap();
        assert_eq!((path.len(), faction), (24, 0));
        assert_eq!(path[0].1, 1000);
        assert_eq!(path[11], ((-1395.34, 2426.15, 88.6607), 0));
        assert!(!running(ENTRY, 11));
        assert!(running(ENTRY, 12));
        assert!(!running(HORNIZ, 12));
        assert_eq!(path[23], ((-1507.21, 2115.12, 62.3578), 0));
    }

    #[test]
    fn melizza_summons_two_pairs_then_three_mixed_pairs() {
        let waves: Vec<_> = (1..=24).filter(|&p| !wave(p).is_empty()).collect();
        assert_eq!(waves, [4, 9]);
        let first = wave(4);
        assert_eq!(first.len(), 4);
        assert_eq!(first[0], first[1]);
        assert_eq!(first[2], first[3]);
        assert_ne!(first[0].1, first[2].1);
        assert!(first.iter().all(|s| s.0 == 4659 && s.2 == 7.));
        assert_eq!(
            wave(9).iter().map(|s| s.0).collect::<Vec<_>>(),
            [4660, 4655, 4660, 4655, 4660, 4655]
        );
    }

    #[test]
    fn melizza_reuses_the_finish_timer_at_horniz() {
        assert_eq!(dialogue_at(12, 0, 199), (&[][..], 1));
        assert_eq!(dialogue_at(12, 199, 200), (&[(200, 7544)][..], 1));
        assert_eq!(dialogue_at(12, 200, 201), (&[][..], 0));
        assert_eq!(dialogue_at(13, 0, 200), (&[][..], 0));
        assert_eq!(PATH[18].0, (-1404.81, 2088.68, 61.8162));
        assert_eq!(dialogue_at(19, 0, 1999), (&[][..], 1));
        assert_eq!(dialogue_at(19, 1999, 2000), (&[(2000, 7550)][..], 4000));
        assert_eq!(
            dialogue_at(19, 2000, 11000),
            (&[(6000, 7551), (11000, 7552)][..], 4000)
        );
        assert_eq!(dialogue_at(19, 15000, 15001), (&[][..], 0));
    }
}
