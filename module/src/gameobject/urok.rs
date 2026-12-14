//! Challenge to Urok, vMaNGOS d9173eca boss_urok.cpp.
use super::{
    game_gameobject,
    lifecycle::{self, game_gameobject_ai_timer, ObjectAction},
    now_micros,
    script::ObjectSummon,
    GameObject,
};
use crate::creatures::{
    eventai::{
        self,
        mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
    },
    SummonLocation,
};
use crate::{spell, WorldEntity};
use spacetimedb::ReducerContext;

pub(super) const BANNER: u32 = 175584;
const MAGE: u32 = 10602;
const MASSACRER: u32 = 10601;
const BOSS: u32 = 10584;
const RUNES: [[f32; 4]; 6] = [
    [-13.7275, -384.816, 48.9746, 3.68265],
    [-27.8804, -385.891, 48.5067, 3.7001],
    [-24.8824, -369.619, 49.7059, 3.4034],
    [-12.3689, -376.475, 49.335, 5.044],
    [-34.5437, -370.233, 50.3396, 5.35816],
    [-47.9095, -369.089, 51.5425, 1.37881],
];

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct Challenge {
    runes: Vec<u64>,
    adds: Vec<u64>,
    deaths: u8,
    ready: u64,
}

pub(super) fn start(ctx: &ReducerContext, banner: &GameObject) {
    let runes = RUNES.map(|[x, y, z, o]| {
        ObjectSummon {
            entry: 175571,
            seconds: 0,
            x_bits: x.to_bits(),
            y_bits: y.to_bits(),
            z_bits: z.to_bits(),
            orientation_bits: o.to_bits(),
        }
        .place_rotated(ctx, banner.guid, [0.; 4])
        .map_or(0, |rune| rune.guid)
    });
    let state = Challenge {
        runes: runes.to_vec(),
        adds: Vec::new(),
        deaths: 0,
        ready: 0,
    };
    lifecycle::schedule(ctx, banner.guid, ObjectAction::Urok(state), 3_000_001);
}

impl Challenge {
    fn summon(
        &self,
        ctx: &ReducerContext,
        banner: &GameObject,
        rune: usize,
        entry: u32,
    ) -> Option<u64> {
        let circle = ctx
            .db
            .game_gameobject()
            .guid()
            .find(*self.runes.get(rune)?)?;
        let at = SummonLocation {
            x: circle.x,
            y: circle.y,
            z: circle.z,
            orientation: 0.,
            lifetime_ms: 400_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        };
        let guid = place_object_summon(ctx, banner, entry, at).ok()?;
        crate::native::spell::send_spell_go(
            ctx,
            guid,
            if entry == BOSS { 16473 } else { 16562 },
            guid,
        );
        eventai::start_zone_combat(ctx, guid);
        Some(guid)
    }

    pub(super) fn open(mut self, ctx: &ReducerContext, banner: &GameObject) {
        for (rune, entry) in [(0, MAGE), (2, MASSACRER), (3, MASSACRER)] {
            let guid = self.summon(ctx, banner, rune, entry).unwrap_or(0);
            self.adds.push(guid);
        }
        // Further waves are driven exclusively by the three tracked deaths.
        lifecycle::schedule(ctx, banner.guid, ObjectAction::Urok(self), u64::MAX);
    }

    fn replacement(
        &mut self,
        dead: u64,
        mage: impl FnOnce() -> bool,
    ) -> Option<(usize, usize, u32)> {
        if dead == 0 || self.deaths >= 8 {
            return None;
        }
        let slot = self.adds.iter().position(|&guid| guid == dead)?;
        self.adds[slot] = 0;
        self.deaths += 1;
        if self.deaths == 8 {
            return Some((slot, 5, BOSS));
        }
        let rune = [1, 4, 5, 1, 2, 3, 5][usize::from(self.deaths - 1)];
        Some((slot, rune, if mage() { MAGE } else { MASSACRER }))
    }

    pub(super) fn clear(&mut self, ctx: &ReducerContext) {
        for guid in self.runes.drain(..) {
            if let Some(rune) = ctx.db.game_gameobject().guid().find(guid) {
                let _ = super::remove_from_script(ctx, &rune);
            }
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, guid: u64, entry: u32) {
    if !matches!(entry, MAGE | MASSACRER) {
        return;
    }
    let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
    else {
        return;
    };
    let timers = ctx.db.game_gameobject_ai_timer();
    let Some(mut timer) = timers.go_guid().find(origin.summoner_guid) else {
        return;
    };
    let ObjectAction::Urok(state) = &mut timer.action else {
        return;
    };
    let Some((slot, rune, next)) = state.replacement(guid, || ctx.random::<u32>() & 1 != 0) else {
        return;
    };
    let Some(banner) = ctx.db.game_gameobject().guid().find(origin.summoner_guid) else {
        return;
    };
    let spawned = state.summon(ctx, &banner, rune, next);
    if next == BOSS {
        state.clear(ctx);
    } else {
        state.adds[slot] = spawned.unwrap_or(0);
    }
    timers.go_guid().update(timer);
}

pub(super) fn strike(ctx: &ReducerContext, banner: &GameObject, user: &WorldEntity) {
    let timers = ctx.db.game_gameobject_ai_timer();
    let Some(mut timer) = timers.go_guid().find(banner.guid) else {
        return;
    };
    let ObjectAction::Urok(state) = &mut timer.action else {
        return;
    };
    let now = now_micros(ctx);
    if state.ready > now {
        return;
    }
    let target = crate::helpers::area_candidates(
        ctx,
        banner.map_id,
        banner.instance_id,
        banner.x,
        banner.y,
        25.,
    )
    .into_iter()
    .filter(|u| !u.dead && matches!(u.entry, MAGE | MASSACRER))
    .filter_map(|u| {
        let at = crate::world::position(ctx, &u);
        let distance = (at.x - banner.x)
            .hypot(at.y - banner.y)
            .hypot(at.z - banner.z)
            - crate::combat::reach::bounding_radius(ctx, &u)
            - 0.389;
        (distance < 20.).then_some((distance.max(0.).to_bits(), u.entry != MAGE, u.guid))
    })
    .min();
    let Some((_, _, guid)) = target else {
        return;
    };
    state.ready = now + 30_000_000;
    timers.go_guid().update(timer);
    let request = spell::CastRequest::new(user.guid, 16452, user.level as u8, guid);
    let _ = spell::begin_cast(ctx, &request, spell::CreatureSpellCasterAdmission::Living);
}

#[test]
fn urok_replaces_only_current_ogres_and_appears_on_death_eight() {
    let mut state = Challenge {
        runes: vec![],
        adds: vec![20, 21, 22],
        deaths: 0,
        ready: 0,
    };
    assert_eq!(state.replacement(9, || false), None);
    for (i, rune) in [1, 4, 5, 1, 2, 3, 5].into_iter().enumerate() {
        let dead = 20 + i as u64;
        assert_eq!(state.replacement(dead, || true), Some((i % 3, rune, MAGE)));
        assert_eq!(state.replacement(dead, || false), None);
        state.adds[i % 3] = dead + 3;
    }
    assert_eq!(state.replacement(27, || unreachable!()), Some((1, 5, BOSS)));
    assert_eq!(state.replacement(28, || unreachable!()), None);
}

// event_banner_destroyed receives no target for some summoned banners.
fn banner_target(target: u64, entry: u32, nearest: impl FnOnce() -> Option<u64>) -> Option<u64> {
    match (target, entry) {
        (0, MAGE | MASSACRER) => nearest(),
        (0, _) => None,
        _ => Some(target),
    }
}

pub(crate) fn destroy(ctx: &ReducerContext, source: &WorldEntity, target: u64) {
    let objects = ctx.db.game_gameobject();
    let Some(guid) = banner_target(target, source.entry, || {
        let p = crate::world::position(ctx, source);
        super::nearest_object(
            objects
                .by_template_scope()
                .filter((BANNER, source.map_id, source.instance_id))
                .filter(|go| !go.despawned),
            [p.x, p.y, p.z],
            40.,
        )
        .map(|go| go.guid)
    }) else {
        return;
    };
    let Some(banner) = objects.guid().find(guid).filter(|go| {
        go.template_entry == BANNER
            && !go.despawned
            && go.map_id == source.map_id
            && go.instance_id == source.instance_id
    }) else {
        return;
    };
    // Cancel also removes all circles, even before the first wave.
    lifecycle::cancel(ctx, guid);
    let _ = super::remove_from_script(ctx, &banner);
}

#[test]
fn destroy_spear_only_falls_back_to_a_nearby_banner_for_underlings() {
    assert_eq!(banner_target(41, MAGE, || unreachable!()), Some(41));
    for entry in [MAGE, MASSACRER] {
        assert_eq!(banner_target(0, entry, || Some(42)), Some(42));
        assert_eq!(banner_target(0, entry, || None), None);
    }
    assert_eq!(banner_target(0, BOSS, || unreachable!()), None);
}
