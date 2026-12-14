//! boss_maexxna.cpp. The client reports the landing, then the player summons the wrap.
use super::*;
use crate::creatures::{
    eventai::mobility::{force_despawn, game_creature_ai_summon_origin, SummonDespawn},
    place_temporary_summon, SummonLocation,
};

pub(super) const BOSS: u32 = 15952;
pub(super) const WRAP: u32 = 16486;
const STUN: u32 = 28622;
const SUMMON: u32 = 28627;
type Point = (f32, f32, f32);
const WALL: [Point; 8] = [
    (3562.40, -3890.35, 314.30),
    (3560.78, -3878.10, 316.18),
    (3554.95, -3863.24, 314.46),
    (3549.02, -3855.07, 311.58),
    (3538.34, -3844.68, 314.21),
    (3526.43, -3838.73, 317.10),
    (3507.84, -3832.71, 319.00),
    (3493.35, -3834.06, 318.71),
];

#[derive(spacetimedb::SpacetimeType)]
pub enum WebCycle {
    Ready,
    Flying(Vec<u64>),
    Stunned(Vec<u64>),
}

fn targets(
    ranked: Vec<(u64, i64)>,
    mut eligible: impl FnMut(u64) -> bool,
    mut roll: impl FnMut() -> u32,
) -> Vec<(u64, Point)> {
    let mut players: Vec<_> = ranked
        .into_iter()
        .skip(1)
        .map(|(guid, _)| guid)
        .filter(|&g| eligible(g))
        .collect();
    let mut wall = WALL.to_vec();
    (0..players.len().min(3))
        .map(|_| {
            let guid = players.swap_remove(roll() as usize % players.len());
            let point = wall.swap_remove(roll() as usize % wall.len());
            (guid, point)
        })
        .collect()
}

fn velocity(from: Point, to: Point) -> (f32, f32, f32) {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    (
        dy.atan2(dx),
        dx.hypot(dy) / 1.5,
        20. + (to.2 - from.2) * 0.5,
    )
}

fn local(ctx: &ReducerContext, guid: u64, instance: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|p| p.is_player() && crate::helpers::in_same_partition(p, 533, instance))
}

fn launch(ctx: &ReducerContext, boss: &WorldEntity) -> Vec<u64> {
    let from = world::position(ctx, boss);
    let eligible = |guid| {
        let Some(player) = local(ctx, guid, boss.instance_id) else {
            return false;
        };
        let at = world::position(ctx, &player);
        !player.dead
            && !crate::auth::is_game_master(ctx, guid)
            && !spell::has_aura(ctx, guid, STUN)
            && crate::nav::has_los(
                ctx,
                533,
                boss.instance_id,
                (from.x, from.y, from.z),
                (at.x, at.y, at.z),
            )
    };
    targets(crate::threat::ranked(ctx, boss.guid), eligible, || {
        ctx.random()
    })
    .into_iter()
    .filter_map(|(guid, wall)| {
        let player = local(ctx, guid, boss.instance_id)?;
        let at = world::position(ctx, &player);
        let (angle, horizontal, vertical) = velocity((at.x, at.y, at.z), wall);
        spell::knock_back::launch(ctx, guid, angle, horizontal, vertical);
        Some(guid)
    })
    .collect()
}

fn wrap(ctx: &ReducerContext, player: &WorldEntity) {
    let at = world::position(ctx, player);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: 0.,
        lifetime_ms: 57000,
        despawn: SummonDespawn::TimedOrDead,
    };
    if place_temporary_summon(ctx, player, WRAP, location).is_ok() {
        // AddAura only. Casting 28627 would also summon a second wrap.
        spell::cast::resolve::apply_script_auras(ctx, SUMMON, player.guid, player, false);
    }
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    boss: &WorldEntity,
    now: u64,
) {
    if now < row.due_ms {
        return;
    }
    let (state, delay) = match row.web {
        WebCycle::Ready => (WebCycle::Flying(launch(ctx, boss)), 2001),
        WebCycle::Flying(mut players) => {
            players.retain(|&guid| {
                let Some(player) = local(ctx, guid, boss.instance_id) else {
                    return false;
                };
                spell::cast::resolve::apply_script_auras(ctx, STUN, guid, &player, false);
                true
            });
            (WebCycle::Stunned(players), 3001)
        }
        WebCycle::Stunned(players) => {
            for guid in players {
                if let Some(player) = local(ctx, guid, boss.instance_id) {
                    wrap(ctx, &player);
                }
            }
            (WebCycle::Ready, 35000)
        }
    };
    row.web = state;
    row.due_ms = now + delay;
    ctx.db.game_creature_reaction().creature_guid().update(row);
}

fn cleanup(player: Option<&WorldEntity>) -> Option<(u64, [u32; 2])> {
    let player = player.filter(|p| !p.dead && p.is_player())?;
    Some((player.guid, [STUN, SUMMON]))
}

pub(super) fn release(ctx: &ReducerContext, guid: u64, instance: u64) {
    let victim = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .and_then(|row| local(ctx, row.summoner_guid, instance));
    if let Some((player, spells)) = cleanup(victim.as_ref()) {
        spell::strip_spell_auras(ctx, player, &spells);
    }
    let _ = force_despawn(ctx, guid, 1);
}

#[test]
fn web_wrap_skips_top_threat_and_launches_three_distinct_players() {
    let ranked = vec![(1, 5), (2, 4), (3, 3), (4, 2), (5, 1), (6, 0)];
    let chosen = targets(ranked, |g| g != 2, || 0);
    assert_eq!(chosen.len(), 3);
    assert_eq!(chosen[0], (3, WALL[0]));
    assert_eq!(chosen[1], (6, WALL[7]));
    assert_eq!(chosen[2], (5, WALL[6]));
    assert_eq!(velocity((0., 0., 1.), (30., 0., 9.)), (0., 20., 24.));
}

#[test]
fn only_a_living_local_player_loses_both_wrap_auras() {
    let mut player = crate::helpers::tests::entity(42, 533, 7, 341, 341);
    assert_eq!(cleanup(None), None);
    assert_eq!(cleanup(Some(&player)), None);
    player.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
    assert_eq!(cleanup(Some(&player)), Some((42, [28622, 28627])));
    player.dead = true;
    assert_eq!(cleanup(Some(&player)), None);
}
