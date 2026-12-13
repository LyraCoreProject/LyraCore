//! Timed outdoor quest events started by area triggers.
use super::{Entrant, SummonDespawn};
use crate::{
    game_creature_ai_summon_expiry, game_gameobject, game_world_entity, spell, time, WorldEntity,
};
use lyracore_protocol::messages::vanilla::Emote;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

fn after(ctx: &ReducerContext, millis: u32) -> ScheduleAt {
    let now = time::now(ctx);
    time::schedule_time(
        ctx,
        now.checked_add(TimeDuration::from_micros(i64::from(millis) * 1000))
            .unwrap_or(now),
    )
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub enum VisitPhase {
    Arrive,
    Salute,
    Depart,
}

#[table(accessor = game_tervosh_visit, scheduled(advance_tervosh_visit))]
pub struct TervoshVisit {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub creature_guid: u64,
    pub life_seq: u64,
    pub phase: VisitPhase,
}
crate::outside_table_catalog!(game_tervosh_visit);

pub(super) const VISIT_MS: u32 = 65_000;

// During teleport-back the next Tervosh stays invisible for three seconds.
// Reserve the visit in its original partition until it becomes visible.
#[table(accessor = game_tervosh_arrival, scheduled(reveal_tervosh),
    index(accessor = by_scope, btree(columns = [map_id, instance_id])))]
pub struct TervoshArrival {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub map_id: u32,
    pub instance_id: u64,
    pub summoner_guid: u64,
}
crate::outside_table_catalog!(game_tervosh_arrival);

pub(super) fn replacement_pending(ctx: &ReducerContext, player: &WorldEntity) -> bool {
    ctx.db
        .game_tervosh_arrival()
        .by_scope()
        .filter((player.map_id, player.instance_id))
        .next()
        .is_some()
}

pub(super) fn replace_after_departure(ctx: &ReducerContext, player: &WorldEntity) {
    ctx.db.game_tervosh_arrival().insert(TervoshArrival {
        scheduled_id: 0,
        scheduled_at: after(ctx, 3000),
        map_id: player.map_id,
        instance_id: player.instance_id,
        summoner_guid: player.guid,
    });
}

#[reducer]
pub fn reveal_tervosh(ctx: &ReducerContext, visit: TervoshArrival) {
    if time::scheduler_authorized(ctx) {
        start_visit(ctx, visit.summoner_guid, visit.map_id, visit.instance_id);
    }
}

pub(super) fn start_visit(ctx: &ReducerContext, summoner: u64, map: u32, instance: u64) -> bool {
    let location = crate::creatures::SummonLocation {
        x: -3476.860_8,
        y: -4106.740_7,
        z: 17.107_151,
        orientation: 5.420_159,
        lifetime_ms: VISIT_MS,
        despawn: SummonDespawn::Timed,
    };
    let Ok(guid) = crate::creatures::eventai::mobility::place_delayed_summon(
        ctx, summoner, map, instance, 4967, location,
    ) else {
        return false;
    };
    let Some(mut mage) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    const NOT_ATTACKABLE_1: u32 = 0x80;
    const IMMUNE_TO_NPC: u32 = 0x200;
    mage.unit_flags |= NOT_ATTACKABLE_1 | IMMUNE_TO_NPC;
    mage.update(ctx);
    ctx.db.game_tervosh_visit().insert(TervoshVisit {
        scheduled_id: 0,
        scheduled_at: after(ctx, 1000),
        creature_guid: guid,
        life_seq: crate::creatures::eventai::mobility::summon_life_seq(ctx, guid),
        phase: VisitPhase::Arrive,
    });
    true
}

fn visual(ctx: &ReducerContext, mage: &WorldEntity, id: u32) {
    let request = spell::CastRequest::new(mage.guid, id, mage.level as u8, mage.guid);
    let _ = spell::begin_cast(ctx, &request, spell::CreatureSpellCasterAdmission::Living);
}

#[reducer]
pub fn advance_tervosh_visit(ctx: &ReducerContext, visit: TervoshVisit) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let Some(mage) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(visit.creature_guid)
        .filter(|m| m.entry == 4967 && !m.dead)
    else {
        return;
    };
    let Some(timer) = ctx
        .db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(mage.guid)
        .filter(|t| t.life_seq == visit.life_seq)
    else {
        return;
    };
    let (phase, delay) = match visit.phase {
        VisitPhase::Arrive => {
            visual(ctx, &mage, 7141);
            (VisitPhase::Salute, 2000)
        }
        VisitPhase::Salute => {
            let at = crate::world::position(ctx, &mage);
            for mut guard in ctx.db.game_world_entity().by_entry().filter(5085u32) {
                if guard.dead
                    || guard.in_combat()
                    || !crate::helpers::in_same_partition(&guard, mage.map_id, mage.instance_id)
                {
                    continue;
                }
                let range = 10.0
                    + crate::combat::reach::bounding_radius(ctx, &mage)
                    + crate::combat::reach::bounding_radius(ctx, &guard);
                if at.dist_sq(&crate::world::position(ctx, &guard)) < range * range {
                    crate::creatures::leg::stop_facing(ctx, &mut guard, (at.x, at.y));
                    let _ = crate::creatures::rest::play_emote(
                        ctx,
                        guard.update(ctx),
                        Emote::OneshotSalute.as_int(),
                        0,
                    );
                }
            }
            (VisitPhase::Depart, 60_000)
        }
        VisitPhase::Depart => {
            // A later visitor may have extended the wait since the salute.
            let remaining = u64::from(timer.remaining_ms)
                .saturating_sub(time::now_ms(ctx).saturating_sub(timer.last_checked_ms));
            if remaining <= 2000 {
                visual(ctx, &mage, 7077);
                return;
            }
            (VisitPhase::Depart, remaining as u32 - 2000)
        }
    };
    ctx.db.game_tervosh_visit().insert(TervoshVisit {
        scheduled_id: 0,
        scheduled_at: after(ctx, delay),
        phase,
        ..visit
    });
}

const POINTS: [[f32; 3]; 3] = [
    [4984.772, 596.975, -1.172],
    [4989.618, 599.530, -1.291],
    [4979.620, 593.845, -0.881],
];

// During the first two waves Murkdeep is invisible and immune. Keep his
// pending appearance here until he joins the hunter in the last wave.
#[table(accessor = game_murloc_wave, scheduled(advance_murloc_wave),
    index(accessor = by_scope, btree(columns = [map_id, instance_id])))]
pub struct MurlocWave {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub map_id: u32,
    pub instance_id: u64,
    pub player_guid: u64,
    pub go_guid: u64,
    pub orientation: f32,
    pub phase: u8,
    pub started_ms: u64,
}
crate::outside_table_catalog!(game_murloc_wave);

pub(super) fn murloc_camp(entrant: &Entrant<'_>) {
    let Entrant { ctx, player } = *entrant;
    let scope = (player.map_id, player.instance_id);
    let waves = ctx.db.game_murloc_wave();
    if waves.by_scope().filter(scope).next().is_some()
        || entrant.creature(10323, Some(100.0)).is_some()
    {
        return;
    }
    let [x, y, z] = POINTS[0];
    let Some((_, go_guid)) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((61927u32, scope.0, scope.1))
        .filter(|go| !go.despawned)
        .filter_map(|go| {
            let d = (go.x - x).powi(2) + (go.y - y).powi(2) + (go.z - z).powi(2);
            (d < 100.0 * 100.0).then_some((d, go.guid))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
    else {
        return;
    };
    let at = crate::world::position(ctx, player);
    waves.insert(MurlocWave {
        scheduled_id: 0,
        scheduled_at: after(ctx, 1000),
        map_id: scope.0,
        instance_id: scope.1,
        player_guid: player.guid,
        go_guid,
        orientation: (y - at.y).atan2(x - at.x).rem_euclid(std::f32::consts::TAU),
        phase: 1,
        started_ms: time::now_ms(ctx),
    });
}

#[reducer]
pub fn advance_murloc_wave(ctx: &ReducerContext, wave: MurlocWave) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(wave.player_guid)
        .filter(|p| !p.dead && crate::helpers::in_same_partition(p, wave.map_id, wave.instance_id))
    else {
        return;
    };
    let Some(fire) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(wave.go_guid)
        .filter(|g| {
            g.map_id == wave.map_id
                && g.instance_id == wave.instance_id
                && g.template_entry == 61927
        })
    else {
        return;
    };
    let at = crate::world::position(ctx, &player);
    let range = 50.0 + 0.389 + crate::combat::reach::bounding_radius(ctx, &player);
    if (at.x - fire.x).powi(2) + (at.y - fire.y).powi(2) + (at.z - fire.z).powi(2) >= range * range
    {
        return;
    }
    let entrant = Entrant {
        ctx,
        player: &player,
    };
    let attack = |entry, [x, y, z]: [f32; 3], lifetime| {
        if let Some(guid) = entrant.summon(
            entry,
            [x, y, z, wave.orientation],
            lifetime,
            SummonDespawn::TimedOrDead,
        ) {
            crate::combat::arm_creature_engagement(ctx, guid, player.guid, true);
        }
    };
    match wave.phase {
        1 => {
            for point in POINTS {
                attack(2202, point, 600_000);
            }
        }
        2 => {
            for point in &POINTS[..2] {
                attack(2205, *point, 600_000);
            }
        }
        3 => {
            attack(2206, POINTS[1], 600_000);
            let elapsed = time::now_ms(ctx).saturating_sub(wave.started_ms);
            if elapsed < 1_800_000 {
                attack(10323, POINTS[0], 1_800_000 - elapsed as u32);
            }
            return;
        }
        _ => return,
    }
    ctx.db.game_murloc_wave().insert(MurlocWave {
        scheduled_id: 0,
        scheduled_at: after(ctx, 30_000),
        phase: wave.phase + 1,
        ..wave
    });
}
