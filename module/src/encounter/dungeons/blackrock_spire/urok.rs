//! boss_urok.cpp. Only the three current underlings advance their own challenge.
use super::*;
use crate::{
    creatures::eventai::mobility::place_object_summon,
    encounter::{
        conditions::key, get_encounter_data, get_encounter_state, script, upsert_state_row,
        ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    },
    game_gameobject,
    gameobject::script::ObjectSummon,
    GameObject,
};
use spacetimedb::rand::Rng;
const BANNER: u32 = 175584;
const BOSS: u32 = 10584;
const ENFORCER: u32 = 10601;
const MAGUS: u32 = 10602;
const RUNES: [(f32, f32, f32, f32); 6] = [
    (-13.7275, -384.816, 48.9746, 3.68265),
    (-27.8804, -385.891, 48.5067, 3.7001),
    (-24.8824, -369.619, 49.7059, 3.4034),
    (-12.3689, -376.475, 49.335, 5.044),
    (-34.5437, -370.233, 50.3396, 5.35816),
    (-47.9095, -369.089, 51.5425, 1.37881),
];
const EVENT: u32 = key(MAP, 240);
const COOLDOWN: u32 = key(MAP, 241);
const CIRCLES: u32 = 300;
const ADDS: u32 = 310;

fn banner(ctx: &ReducerContext, i: u64) -> Option<GameObject> {
    script::guid(ctx, i, BANNER)
        .and_then(|id| ctx.db.game_gameobject().guid().find(id))
        .filter(|go| go.instance_id == i && !go.despawned)
}

pub(crate) fn created(ctx: &ReducerContext, go: &GameObject) {
    let i = go.instance_id;
    if let Some(previous) = banner(ctx, i) {
        remove_runes(ctx, i);
        let _ = crate::gameobject::remove_from_script(ctx, &previous);
    }
    script::remember(ctx, i, BANNER, go.guid);
    let generation = get_encounter_data(ctx, i, COOLDOWN).wrapping_add(1);
    upsert_state_row(ctx, i, COOLDOWN, ENCOUNTER_NOT_STARTED, generation);
    upsert_state_row(ctx, i, EVENT, ENCOUNTER_IN_PROGRESS, 0);
    for (n, (x, y, z, orientation)) in RUNES.into_iter().enumerate() {
        let rune = ObjectSummon {
            entry: 175571,
            seconds: 0,
            x_bits: 0,
            y_bits: 0,
            z_bits: 0,
            orientation_bits: 0,
        };
        if let Ok(circle) = rune.place_at(
            ctx,
            (MAP, i),
            crate::world::Position {
                x,
                y,
                z,
                orientation,
            },
            0,
            [0.0; 4],
        ) {
            script::remember(ctx, i, CIRCLES + n as u32, circle.guid);
        }
    }
    later(ctx, i, 3000, SpireStep::Ogres(generation));
}

fn remove_runes(ctx: &ReducerContext, i: u64) {
    for n in 0..6 {
        if let Some(go) = script::guid(ctx, i, CIRCLES + n)
            .and_then(|id| ctx.db.game_gameobject().guid().find(id))
        {
            let _ = crate::gameobject::remove_from_script(ctx, &go);
        }
    }
}

fn visual(entry: u32) -> u32 {
    if entry == BOSS {
        16473
    } else {
        16562
    }
}

fn spawn(ctx: &ReducerContext, go: &GameObject, n: usize, entry: u32, slot: u32) {
    let i = go.instance_id;
    let Some(circle) = script::guid(ctx, i, CIRCLES + n as u32)
        .and_then(|id| ctx.db.game_gameobject().guid().find(id))
    else {
        return;
    };
    let Ok(id) = place_object_summon(
        ctx,
        go,
        entry,
        SummonLocation {
            x: circle.x,
            y: circle.y,
            z: circle.z,
            orientation: 0.0,
            lifetime_ms: 400000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    ) else {
        return;
    };
    if entry != BOSS {
        script::remember(ctx, i, slot, id);
    }
    crate::native::spell::send_spell_go(ctx, id, visual(entry), id);
    start_zone_combat(ctx, id);
}

fn replacement(dead: u32, mage: bool) -> Option<(usize, u32)> {
    match dead {
        1..=7 => Some((
            [1, 4, 5, 1, 2, 3, 5][dead as usize - 1],
            if mage { MAGUS } else { ENFORCER },
        )),
        8 => Some((5, BOSS)),
        _ => None,
    }
}

fn origin(ctx: &ReducerContext, id: u64) -> Option<GameObject> {
    let source = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(id)?
        .summoner_guid;
    ctx.db
        .game_gameobject()
        .guid()
        .find(source)
        .filter(|g| g.template_entry == BANNER && !g.despawned && g.map_id == MAP)
}

pub(crate) fn died(ctx: &ReducerContext, id: u64) {
    let Some(go) = origin(ctx, id) else { return };
    let i = go.instance_id;
    let Some(slot) = (ADDS..ADDS + 3).find(|&s| script::guid(ctx, i, s) == Some(id)) else {
        return;
    };
    script::remember(ctx, i, slot, 0);
    let dead = get_encounter_data(ctx, i, EVENT) + 1;
    if let Some((n, entry)) = replacement(dead, dead < 8 && ctx.rng().gen_range(0..2) == 1) {
        spawn(ctx, &go, n, entry, slot);
        if entry == BOSS {
            remove_runes(ctx, i);
        }
        upsert_state_row(
            ctx,
            i,
            EVENT,
            if entry == BOSS {
                ENCOUNTER_DONE
            } else {
                ENCOUNTER_IN_PROGRESS
            },
            dead,
        );
    }
}

fn distance(ctx: &ReducerContext, u: &WorldEntity, go: &GameObject) -> f32 {
    let p = crate::world::position(ctx, u);
    (p.x - go.x).hypot(p.y - go.y).hypot(p.z - go.z)
}

fn adds(ctx: &ReducerContext, i: u64) -> impl Iterator<Item = WorldEntity> + '_ {
    (ADDS..ADDS + 3)
        .filter_map(move |s| script::guid(ctx, i, s))
        .filter_map(move |id| ctx.db.game_world_entity().guid().find(id))
        .filter(move |u| u.instance_id == i && !u.dead && origin(ctx, u.guid).is_some())
}

pub(crate) fn used(ctx: &ReducerContext, go: &GameObject, user: &WorldEntity) {
    let i = go.instance_id;
    if get_encounter_state(ctx, i, COOLDOWN) != ENCOUNTER_NOT_STARTED {
        return;
    }
    let nearest = adds(ctx, i)
        .map(|u| (distance(ctx, &u, go), u))
        .filter(|(d, _)| *d <= 20.0)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(b.1.entry.cmp(&a.1.entry)));
    if let Some((_, u)) = nearest {
        let generation = get_encounter_data(ctx, i, COOLDOWN);
        upsert_state_row(ctx, i, COOLDOWN, ENCOUNTER_IN_PROGRESS, generation);
        later(ctx, i, 30000, SpireStep::SpearReady(generation));
        let _ = spell::resolve_cast(
            ctx,
            &spell::CastRequest::new(user.guid, 16452, user.level as u8, u.guid),
        );
    }
}

pub(crate) fn destroyed(ctx: &ReducerContext, id: u64) {
    if let Some(go) = origin(ctx, id) {
        remove_runes(ctx, go.instance_id);
        let _ = crate::gameobject::remove_from_script(ctx, &go);
    }
}

fn approach(distance: f32) -> Option<bool> {
    (distance <= 50.0).then_some(distance <= 1.5)
}

pub(super) fn advance(ctx: &ReducerContext, i: u64, step: SpireStep) {
    let Some(go) = banner(ctx, i) else { return };
    let generation = get_encounter_data(ctx, i, COOLDOWN);
    match step {
        SpireStep::SpearReady(g) if generation == g => {
            upsert_state_row(ctx, i, COOLDOWN, ENCOUNTER_NOT_STARTED, g)
        }
        SpireStep::Ogres(g) if generation == g => {
            for (slot, n, entry) in [
                (ADDS, 0, MAGUS),
                (ADDS + 1, 2, ENFORCER),
                (ADDS + 2, 3, ENFORCER),
            ] {
                spawn(ctx, &go, n, entry, slot);
            }
            later(ctx, i, 1000, SpireStep::CheckBanner(g));
        }
        SpireStep::CheckBanner(g) if generation == g => {
            let mut any = false;
            for u in adds(ctx, i) {
                any = true;
                if u.in_combat() || spell::has_aura(ctx, u.guid, 16557) {
                    continue;
                }
                let d = distance(ctx, &u, &go);
                match approach(d) {
                    Some(true) => {
                        let mut request =
                            spell::CastRequest::new(u.guid, 16557, u.level as u8, u.guid);
                        request.dest = Some((go.x, go.y, go.z));
                        let _ = spell::resolve_cast(ctx, &request);
                    }
                    Some(false) => {
                        let p = crate::world::position(ctx, &u);
                        let _ = crate::creatures::leg::move_to_point(
                            ctx,
                            u.guid,
                            go.x + (p.x - go.x) * 0.5 / d,
                            go.y + (p.y - go.y) * 0.5 / d,
                            go.z,
                            true,
                        );
                    }
                    None => {}
                }
            }
            if any {
                later(ctx, i, 1000, SpireStep::CheckBanner(g));
            }
        }
        _ => {}
    }
}

#[test]

fn urok_arrives_with_lightning_on_the_eighth_death_only() {
    assert_eq!(replacement(8, true), Some((5, BOSS)));
    assert_eq!(visual(BOSS), 16473);
    assert_eq!(replacement(9, false), None);
}

#[test]

fn enforcers_replace_fallen_ogres_in_rune_order() {
    assert_eq!(
        (1..8)
            .map(|n| replacement(n, false).unwrap())
            .collect::<Vec<_>>(),
        [1, 4, 5, 1, 2, 3, 5].map(|n| (n, ENFORCER))
    );
    assert_eq!(visual(ENFORCER), 16562);
}

#[test]

fn idle_magus_approaches_then_channels_at_contact() {
    assert_eq!(replacement(1, true), Some((1, MAGUS)));
    assert_eq!(approach(50.1), None);
    assert_eq!(approach(50.0), Some(false));
    assert_eq!(approach(1.5), Some(true));
}
