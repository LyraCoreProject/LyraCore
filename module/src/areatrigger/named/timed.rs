//! Timed outdoor quest events started by area triggers.
use super::{Entrant, SummonDespawn};
use crate::creatures::eventai::{mobility, CreatureReactState};
use crate::{
    game_creature_ai_summon_expiry, game_gameobject, game_world_entity, spell, time, WorldEntity,
};
use lyracore_protocol::messages::vanilla::Emote;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(super) fn after(ctx: &ReducerContext, millis: u32) -> ScheduleAt {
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

#[table(
    accessor = game_tervosh_visit,
    name = "volatile_game_tervosh_visit",
    scheduled(advance_tervosh_visit),
)]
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
#[table(
    accessor = game_tervosh_arrival,
    name = "volatile_game_tervosh_arrival",
    scheduled(reveal_tervosh),
    index(accessor = by_scope, btree(columns = [map_id, instance_id])),
)]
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
        x: -3_476.860_8,
        y: -4_106.740_7,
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
    [4979.62, 593.845, -0.881],
];

const MURKDEEP: u32 = 10323;
const IMMUNE_TO_PLAYERS_AND_NPCS: u32 = 0x100 | 0x200;

// Set both flags before insertion so even the first AOI grant sees the hidden phase.
pub(crate) fn prepare_murkdeep(entity: &mut WorldEntity) {
    if entity.entry == MURKDEEP {
        entity.unit_flags |= IMMUNE_TO_PLAYERS_AND_NPCS;
    }
}

pub(crate) fn hidden_murkdeep(entity: &WorldEntity) -> bool {
    entity.entry == MURKDEEP
        && entity.unit_flags & IMMUNE_TO_PLAYERS_AND_NPCS == IMMUNE_TO_PLAYERS_AND_NPCS
}

#[table(
    accessor = game_murloc_wave,
    name = "volatile_game_murloc_wave",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct MurlocWave {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub life_seq: u64,
    pub player_guid: u64,
    pub go_guid: u64,
    pub phase: u8,
}
crate::outside_table_catalog!(game_murloc_wave);

pub(super) fn murloc_camp(entrant: &Entrant<'_>) {
    let Entrant { ctx, player } = *entrant;
    if entrant.creature(MURKDEEP, Some(100.0)).is_some() {
        return;
    }
    let [x, y, z] = POINTS[0];
    let at = crate::world::position(ctx, player);
    let orientation = (y - at.y).atan2(x - at.x).rem_euclid(std::f32::consts::TAU);
    let Some(guid) = entrant.summon(
        MURKDEEP,
        [x, y, z, orientation],
        1_800_000,
        SummonDespawn::TimedOrDead,
    ) else {
        return;
    };
    // An active summon keeps updating without nearby viewers. Do not answer
    // its own waves' calls for assistance while hidden.
    if mobility::set_active_object(ctx, guid, true).is_err()
        || mobility::set_react_state(ctx, guid, CreatureReactState::Passive).is_err()
    {
        return;
    }
    let go_guid = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((61927u32, player.map_id, player.instance_id))
        .filter(|go| !go.despawned)
        .filter_map(|go| {
            let d = (go.x - x).powi(2) + (go.y - y).powi(2) + (go.z - z).powi(2);
            (d < 100.0 * 100.0).then_some((d, go.guid))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map_or(0, |(_, guid)| guid);
    // A reused summon guid supersedes any pending update from its previous life.
    ctx.db.game_murloc_wave().creature_guid().delete(guid);
    ctx.db.game_murloc_wave().insert(MurlocWave {
        creature_guid: guid,
        instance_id: player.instance_id,
        due_ms: time::now_ms(ctx) + 1000,
        life_seq: mobility::summon_life_seq(ctx, guid),
        player_guid: player.guid,
        go_guid,
        phase: 1,
    });
}

fn player_at_fire(
    ctx: &ReducerContext,
    wave: &MurlocWave,
    boss: &WorldEntity,
) -> Option<WorldEntity> {
    let player = ctx.db.game_world_entity().guid().find(wave.player_guid)?;
    let fire = ctx.db.game_gameobject().guid().find(wave.go_guid)?;
    if player.dead
        || !crate::helpers::in_same_partition(&player, boss.map_id, boss.instance_id)
        || fire.despawned
        || fire.map_id != boss.map_id
        || fire.instance_id != boss.instance_id
        || fire.template_entry != 61927
    {
        return None;
    }
    let at = crate::world::position(ctx, &player);
    let range = 50.0 + 0.389 + crate::combat::reach::bounding_radius(ctx, &player);
    let distance_sq = (at.x - fire.x).powi(2) + (at.y - fire.y).powi(2) + (at.z - fire.z).powi(2);
    (distance_sq < range * range).then_some(player)
}

// npc_murkdeepAI::UpdateAI uses timer < diff, so equality waits a tick.
pub(crate) fn update_murlocs(ctx: &ReducerContext, scope: &crate::creatures::TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_murloc_wave();
    for wave in rows
        .by_due()
        .filter(..now)
        .filter(|wave| scope.owns(wave.creature_guid, wave.instance_id))
        .collect::<Vec<_>>()
    {
        rows.creature_guid().delete(wave.creature_guid);
        advance_murloc_wave(ctx, wave, now);
    }
}

fn next_wave(phase: u8, cancelled: bool, now: u64) -> (u8, u64) {
    if cancelled {
        (0, now)
    } else {
        (phase + 1, now + 30_000)
    }
}

fn advance_murloc_wave(ctx: &ReducerContext, wave: MurlocWave, now: u64) {
    let Some(mut boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(wave.creature_guid)
        .filter(|boss| !boss.dead && hidden_murkdeep(boss))
    else {
        return;
    };
    if wave.life_seq == 0 || mobility::summon_life_seq(ctx, boss.guid) != wave.life_seq {
        return;
    }
    if wave.phase == 0 {
        crate::creatures::despawn_creature_entity(ctx, boss.guid);
        return;
    }
    let mut cancelled = false;
    let (entry, points) = match wave.phase {
        1 => (2202, &POINTS[..]),
        2 => (2205, &POINTS[..2]),
        3 => (2206, &POINTS[1..2]),
        _ => return,
    };
    let orientation = crate::world::position(ctx, &boss).orientation;
    for &[x, y, z] in points {
        if let Ok(guid) = crate::creatures::place_temporary_summon(
            ctx,
            &boss,
            entry,
            crate::creatures::SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 600_000,
                despawn: SummonDespawn::TimedOrDead,
            },
        ) {
            // JustSummoned resolves the entrant after creating each member.
            if let Some(player) = player_at_fire(ctx, &wave, &boss) {
                crate::combat::arm_creature_engagement(ctx, guid, player.guid, true);
            } else {
                crate::creatures::despawn_creature_entity(ctx, guid);
                cancelled = true;
            }
        }
    }
    if wave.phase == 3 {
        let Some(player) = player_at_fire(ctx, &wave, &boss) else {
            crate::creatures::despawn_creature_entity(ctx, boss.guid);
            return;
        };
        if mobility::set_react_state(ctx, boss.guid, CreatureReactState::Aggressive).is_err() {
            return;
        }
        boss.unit_flags &= !IMMUNE_TO_PLAYERS_AND_NPCS;
        let boss = boss.update(ctx);
        crate::aoi::refresh_entity(ctx, boss.guid);
        crate::combat::arm_creature_engagement(ctx, boss.guid, player.guid, true);
        return;
    }
    let (phase, due_ms) = next_wave(wave.phase, cancelled, now);
    ctx.db.game_murloc_wave().insert(MurlocWave {
        phase,
        due_ms,
        ..wave
    });
}

#[test]
fn murkdeep_rearms_from_the_ai_update_and_defers_cancelled_wave_cleanup() {
    assert_eq!(next_wave(1, false, 1_500), (2, 31_500));
    assert_eq!(next_wave(2, false, 32_000), (3, 62_000));
    for phase in [1, 2] {
        assert_eq!(next_wave(phase, true, 32_000), (0, 32_000));
    }
}
