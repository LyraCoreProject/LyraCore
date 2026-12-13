//! HardcodedEvents.cpp HandleActiveCity and scourge_invasion.cpp PallidHorrorAI.
use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
use crate::creatures::{
    self,
    eventai::{self, mobility, MovementOperation, StartWaypoints},
    patrol::{CreatureFormation, FORMATION_MOVE},
    SummonLocation,
};
use crate::encounter::dungeons::dialogue::zone_yell;
use crate::saved_variable::game_saved_variable;
use crate::{game_melee_attack, game_world_entity, spell, time, WorldEntity};
use spacetimedb::{rand::Rng, reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const UNDERCITY: u32 = super::INVASION * 10_000 + 1497;
const STORMWIND: u32 = super::INVASION * 10_000 + 1519;
const LEADERS: [u32; 2] = [16394, 16382];
const YELLS: [u32; 8] = [12329, 12327, 12326, 12342, 12343, 12330, 12328, 12325];

struct City {
    timer: u32,
    routes: [(u32, [f32; 4]); 2],
    crystal: u32,
}

const STORMWIND_START: [f32; 4] = [-8578.15, 886.382, 87.3148, 0.586275];
const CITIES: [City; 2] = [
    City {
        timer: UNDERCITY,
        routes: [
            (149702, [1595.87, 440.539, -46.3349, 2.28207]),
            (149701, [1659.2, 265.988, -62.1788, 3.64283]),
        ],
        crystal: 28699,
    },
    City {
        timer: STORMWIND,
        // Both districts start at the same coordinates in SummonPallid.
        routes: [(151901, STORMWIND_START), (151902, STORMWIND_START)],
        crystal: 28424,
    },
];

#[table(accessor = game_scourge_city)]
pub struct CityAttack {
    #[primary_key]
    pub timer: u32,
    #[unique]
    pub leader: u64,
    pub heading: f32,
    // Keep failed slots empty so the remaining members retain their angles.
    pub escort: Vec<u64>,
}

#[table(accessor = game_scourge_city_action, scheduled(scourge_city_action))]
pub struct CityAction {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub leader: u64,
    pub yell_ms: u64,
    pub strike_ms: u64,
}

crate::outside_table_catalog!(game_scourge_city, game_scourge_city_action);

fn due(now: u32, deadline: u32, present: bool) -> bool {
    !present && deadline < now
}

pub(super) fn follow(ctx: &ReducerContext, running: bool) {
    let now = time::now_secs(ctx) as u32;
    for city in &CITIES {
        let attack = ctx.db.game_scourge_city().timer().find(city.timer);
        if !running {
            if let Some(attack) = attack {
                creatures::despawn_creature_entity(ctx, attack.leader);
            }
            super::save(ctx, city.timer, now);
            continue;
        }
        let Some(deadline) = ctx.db.game_saved_variable().variable_id().find(city.timer) else {
            super::save(ctx, city.timer, now);
            continue;
        };
        if due(now, deadline.value, attack.is_some()) {
            start(ctx, city);
        }
    }
}

fn start(ctx: &ReducerContext, city: &City) {
    let (path, [x, y, z, orientation]) = city.routes[ctx.rng().gen_range(0..2)];
    let entry = LEADERS[ctx.rng().gen_range(0..2)];
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 0,
        despawn: mobility::SummonDespawn::WithCorpse,
    };
    // A map summon on the Eastern Kingdoms has no Unit summoner.
    let Ok(leader) = mobility::place_delayed_summon(ctx, 0, 0, 0, entry, location) else {
        return;
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(leader) else {
        return;
    };
    let _ = mobility::set_active_object(ctx, leader, true);
    let _ = spell::cast_triggered(ctx, leader, 28313, unit.level as u8, leader);
    eventai::movement::apply(
        ctx,
        leader,
        creatures::current_definition_revision(ctx, leader),
        MovementOperation::StartWaypoints(StartWaypoints {
            origin: 3,
            entry: path,
            guid: 0,
            point: 0,
            delay_ms: 0,
            repeat: false,
        }),
    );
    let count = ctx.rng().gen_range(5..=9);
    let escort = (0..count)
        .map(|_| {
            let at = SummonLocation {
                x,
                y,
                z,
                orientation: 0.0,
                lifetime_ms: 3_600_000,
                despawn: mobility::SummonDespawn::TimedOrDead,
            };
            let Ok(guid) = creatures::place_temporary_summon(ctx, &unit, 16383, at) else {
                return 0;
            };
            let _ = mobility::set_active_object(ctx, guid, true);
            if let Some(member) = ctx.db.game_world_entity().guid().find(guid) {
                let _ = spell::cast_triggered(ctx, guid, 28234, member.level as u8, guid);
            }
            guid
        })
        .collect();
    ctx.db.game_scourge_city().insert(CityAttack {
        timer: city.timer,
        leader,
        heading: orientation,
        escort,
    });
    let first = time::now_ms(ctx) + 5000;
    schedule(ctx, leader, first, first, 5000);
}

impl CityAttack {
    fn members<'a>(&'a self, ctx: &'a ReducerContext) -> impl Iterator<Item = u64> + 'a {
        self.escort.iter().copied().filter(move |&guid| {
            guid != 0
                && ctx
                    .db
                    .game_creature_ai_summon_origin()
                    .creature_guid()
                    .find(guid)
                    .is_some_and(|origin| origin.summoner_guid == self.leader)
        })
    }

    fn slot(&self, guid: u64) -> Option<CreatureFormation> {
        let i = self.escort.iter().position(|&member| member == guid)?;
        Some(CreatureFormation {
            source_guid: guid,
            leader_guid: self.leader,
            distance: 5.0,
            angle: self.heading + std::f32::consts::TAU * i as f32 / self.escort.len() as f32
                - std::f32::consts::PI,
            options: FORMATION_MOVE,
            respawn_in_formation: false,
        })
    }
}

pub(crate) fn formation(ctx: &ReducerContext, guid: u64) -> Option<CreatureFormation> {
    let leader = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)?
        .summoner_guid;
    ctx.db.game_scourge_city().leader().find(leader)?.slot(guid)
}

fn schedule(ctx: &ReducerContext, leader: u64, yell_ms: u64, strike_ms: u64, delay_ms: i64) {
    let at = time::now(ctx) + TimeDuration::from_micros(delay_ms * 1000);
    ctx.db.game_scourge_city_action().insert(CityAction {
        id: 0,
        scheduled_at: time::schedule_time(ctx, at),
        leader,
        yell_ms,
        strike_ms,
    });
}

#[reducer]
pub fn scourge_city_action(ctx: &ReducerContext, action: CityAction) {
    if !time::scheduler_authorized(ctx)
        || ctx
            .db
            .game_scourge_city()
            .leader()
            .find(action.leader)
            .is_none()
    {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(action.leader)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let now = time::now_ms(ctx);
    let mut strike = action.strike_ms;
    let mut yell = action.yell_ms;
    let at = crate::world::position(ctx, &unit);
    for guard in
        crate::helpers::area_candidates(ctx, unit.map_id, unit.instance_id, at.x, at.y, 25.0)
    {
        if matches!(
            guard.entry,
            13839 | 1756 | 16432 | 5624 | 7980 | 68 | 1748 | 10181 | 2425
        ) && !guard.dead
            && !guard.is_player()
            && crate::world::distance_sq(ctx, &unit, &guard) <= 25.0 * 25.0
            && ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(guard.guid)
                .is_none()
            && crate::nav::has_los(
                ctx,
                unit.map_id,
                unit.instance_id,
                at.point(),
                crate::world::position(ctx, &guard).point(),
            )
        {
            crate::combat::arm_creature_engagement(ctx, guard.guid, unit.guid, false);
        }
    }
    if now >= strike {
        if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(unit.guid) {
            let _ =
                spell::cast_triggered(ctx, unit.guid, 28364, unit.level as u8, attack.target_guid);
        }
        strike = now + ctx.rng().gen_range(11_000..=81_000);
    }
    if now >= yell {
        zone_yell(ctx, unit, YELLS[ctx.rng().gen_range(0..YELLS.len())]);
        yell = now + ctx.rng().gen_range(65_000..=300_000);
    }
    schedule(
        ctx,
        action.leader,
        yell,
        strike,
        (strike.min(yell) - now).min(2000) as i64,
    );
}

pub(crate) fn died(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(attack) = ctx.db.game_scourge_city().leader().find(unit.guid) else {
        return;
    };
    let Some(city) = CITIES.iter().find(|city| city.timer == attack.timer) else {
        return;
    };
    for (entry, line) in [(1748, 12318), (10181, 12331)] {
        if let Some(speaker) = eventai::scourge::nearby(ctx, unit, entry, 100)
            .first()
            .and_then(|&id| ctx.db.game_world_entity().guid().find(id))
        {
            zone_yell(ctx, speaker, line);
        }
    }
    for guid in attack.members(ctx) {
        crate::combat::force_creature_death(ctx, guid);
    }
    eventai::scourge::death_cast(ctx, unit, city.crystal, unit.guid);
    let now = time::now_secs(ctx) as u32;
    super::save(
        ctx,
        attack.timer,
        now.saturating_add(ctx.rng().gen_range(2700..=3600)),
    );
}

pub(crate) fn removed(ctx: &ReducerContext, leader: u64) {
    let cities = ctx.db.game_scourge_city();
    let Some(attack) = cities.leader().find(leader) else {
        return;
    };
    cities.leader().delete(leader);
    for guid in attack.members(ctx) {
        creatures::despawn_creature_entity(ctx, guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_capital_waits_past_its_deadline_and_for_the_previous_leader_to_leave() {
        assert!(!due(99, 100, false));
        assert!(!due(100, 100, false));
        assert!(!due(101, 100, true));
        assert!(due(101, 100, false));
        assert_eq!(
            CITIES.map(|city| (city.timer, city.routes.map(|r| r.0), city.crystal)),
            [
                (171497, [149702, 149701], 28699),
                (171519, [151901, 151902], 28424),
            ]
        );
        assert_eq!(CITIES[1].routes[0].1, CITIES[1].routes[1].1);
    }

    #[test]
    fn missing_flameshockers_leave_a_gap_in_the_five_yard_ring() {
        let attack = CityAttack {
            timer: UNDERCITY,
            leader: 10,
            heading: 0.5,
            escort: vec![1, 0, 3, 4, 5, 6],
        };
        let first = attack.slot(1).unwrap();
        let fourth = attack.slot(4).unwrap();
        assert_eq!(first.leader_guid, 10);
        assert_eq!(first.distance, 5.0);
        assert!((fourth.angle - first.angle - std::f32::consts::PI).abs() < 1e-5);
        assert!(attack.slot(7).is_none());
    }
}
