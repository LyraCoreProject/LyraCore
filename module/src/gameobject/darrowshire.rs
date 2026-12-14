//! eastern_plaguelands.cpp, go_darrowshire_triggerAI. The bundle owns the
//! phase clock, reinforcement clocks and the exact summons to remove.
pub(crate) mod reunion;

use super::{
    game_gameobject,
    lifecycle::{self, game_gameobject_ai_timer, ObjectAction},
    named_use::nearby_creature,
    now_micros, GameObject,
};
use crate::{
    creatures::{
        eventai::{
            self,
            mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
        },
        leg::ScriptedMove,
        tick::{game_creature_spline, CreaturePathPoint},
        SummonLocation,
    },
    encounter::dungeons::dialogue::say_by_guid,
    game_world_entity, world, WorldEntity,
};
use lyracore_shared::{
    constants::unit_flags::{IMMUNE_TO_NPC, NOT_SELECTABLE},
    faction::{team_for_race, TEAM_HORDE},
};
use spacetimedb::ReducerContext;

pub(crate) const BUNDLE: u32 = 177526;
const DEFENDER: u32 = 10948;
const DAVIL: u32 = 10944;
const HORGUS: u32 = 10946;
const CAPTAIN: u32 = 10937;
const MARDUK: u32 = 10939;
const CORRUPTED: u32 = 10938;
const BLOODLETTER: u32 = 10954;
pub(crate) const JOSEPH: u32 = 10936;
const CROKFORD: u32 = 10945;
const POINTS: [[f32; 3]; 8] = [
    [1500.04, -3662.67, 82.832],
    [1506.17, -3686.72, 82.8769],
    [1512.81, -3724.64, 87.12099],
    [1537.6, -3677.1, 88.7],
    [1484.68, -3668.74, 80.6953],
    [1493.53, -3695.01, 80.1347],
    [1505.28, -3718.83, 83.343],
    [1446.8, -3694.27, 76.5966],
];
const PATROL: [usize; 4] = [5, 7, 4, 6];

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct Battle {
    pub faction: u32,
    pub phase: u8,
    pub next_phase: u64,
    pub waves: Vec<u64>,
    pub summons: Vec<u64>,
    pub davil: u64,
    pub horgus: u64,
    pub captain: u64,
    pub marduk: u64,
    pub corrupted: u64,
}

fn faction(ctx: &ReducerContext, go: &GameObject) -> u32 {
    if crate::terrain::area_at(ctx, go.map_id, go.x, go.y).is_none_or(|area| area.id == 0) {
        return 0;
    }
    crate::aoi::nearby_viewers(ctx, go.map_id, go.instance_id, go.cell)
        .filter_map(|v| ctx.db.game_world_entity().guid().find(v.guid))
        .find(|p| {
            let at = world::position(ctx, p);
            !p.dead
                && (at.x - go.x).hypot(at.y - go.y)
                    < 20.389 + crate::combat::reach::bounding_radius(ctx, p)
                && !crate::auth::is_game_master(ctx, p.guid)
                && crate::quest::quest_is_incomplete(ctx, p.guid, 5721)
        })
        .map_or(0, |p| {
            if team_for_race(p.race()) == TEAM_HORDE {
                85
            } else {
                57
            }
        })
}

pub(super) fn start(ctx: &ReducerContext, go: &GameObject) {
    let duplicate = super::nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((BUNDLE, go.map_id, go.instance_id))
            .filter(|other| other.guid != go.guid && !other.despawned),
        [go.x, go.y, go.z],
        100.0,
    )
    .is_some();
    if duplicate {
        lifecycle::schedule(ctx, go.guid, ObjectAction::Delete, 0);
        return;
    }
    Battle::new(now_micros(ctx), faction(ctx, go)).schedule(ctx, go.guid);
}

fn patrol(ctx: &ReducerContext, unit: &WorldEntity, point: usize, speed: f32, first: bool) {
    let [x, y, z] = POINTS[PATROL[point]];
    let from = world::position(ctx, unit);
    let distance = (from.x - x).hypot(from.y - y).hypot(from.z - z);
    let _ = ScriptedMove {
        to: (x, y, z),
        run: first && unit.entry != BLOODLETTER,
        travel_ms: (distance * 1000.0 / speed) as u32,
        pathfinding: true,
        inform_point: Some(point as u32),
    }
    .start(ctx, unit.guid);
}

fn wander(ctx: &ReducerContext, guid: u64) {
    use eventai::{
        movement, DefaultMovement, IdleMovementIntent, MovementOperation, RandomMovementIntent,
    };
    movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetDefault(DefaultMovement {
            idle: IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                radius_yd: 0,
            }),
            always_replace: true,
        }),
    );
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry == JOSEPH && !unit.dead {
        reunion::arrived(ctx, unit, point);
        return;
    }
    if !matches!(unit.entry, CAPTAIN | DAVIL | BLOODLETTER | DEFENDER)
        || unit.dead
        || point > 3
        || crate::combat::is_engaged(ctx, unit.guid)
    {
        return;
    }
    let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
    else {
        return;
    };
    if !ctx
        .db
        .game_gameobject_ai_timer()
        .go_guid()
        .find(origin.summoner_guid)
        .is_some_and(
            |t| matches!(t.action,ObjectAction::Darrowshire(b) if b.summons.contains(&unit.guid)),
        )
    {
        return;
    }
    if unit.entry == DEFENDER {
        wander(ctx, unit.guid);
    } else {
        patrol(ctx, unit, (point as usize + 1) % 4, 5.0, false);
    }
}

fn living(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead)
}

fn scatter(ctx: &ReducerContext, map: u32, center: [f32; 3], radius: f32) -> [f32; 3] {
    crate::nav::ground_point(ctx, map, center, radius, || ctx.random::<f32>()).unwrap_or(center)
}

impl Battle {
    fn new(now: u64, faction: u32) -> Self {
        Self {
            faction,
            phase: 0,
            next_phase: now + 6_000_000,
            waves: vec![now + 15_000_000, now + 17_000_000, 0, 0, 0, 0, 0],
            summons: vec![],
            davil: 0,
            horgus: 0,
            captain: 0,
            marduk: 0,
            corrupted: 0,
        }
    }

    fn deadline(&self) -> u64 {
        self.waves
            .iter()
            .copied()
            .chain([self.next_phase])
            .filter(|&t| t != 0)
            .min()
            .expect("two permanent waves")
    }

    fn schedule(self, ctx: &ReducerContext, guid: u64) {
        let delay = self.deadline().saturating_sub(now_micros(ctx));
        lifecycle::schedule(ctx, guid, ObjectAction::Darrowshire(self), delay);
    }

    fn summon(
        &mut self,
        ctx: &ReducerContext,
        go: &GameObject,
        entry: u32,
        [x, y, z]: [f32; 3],
    ) -> Option<u64> {
        let guid = mobility::place_object_summon(
            ctx,
            go,
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation: if entry == CROKFORD { 0.0402176 } else { 0.0 },
                lifetime_ms: if entry == JOSEPH { 600_000 } else { 120_000 },
                despawn: SummonDespawn::TimedOrDead,
            },
        )
        .ok()?;
        if matches!(entry, JOSEPH | CROKFORD) {
            return Some(guid);
        }
        self.summons.push(guid);
        let mut unit = living(ctx, guid)?;
        if matches!(entry, DAVIL | CAPTAIN | 10948..=10950) {
            unit.faction_template = self.faction;
            unit = unit.update(ctx);
        }
        match entry {
            MARDUK => {
                unit.unit_flags |= NOT_SELECTABLE | IMMUNE_TO_NPC;
                unit.update(ctx);
                let _ = mobility::force_despawn(ctx, guid, 12_000);
            }
            DAVIL | CAPTAIN | BLOODLETTER | DEFENDER if entry != DEFENDER || self.phase == 0 => {
                let point = if entry == BLOODLETTER { 0 } else { 2 };
                let [x, y, z] = POINTS[PATROL[point]];
                let origins = ctx.db.game_creature_ai_summon_origin();
                if let Some(mut origin) = origins.creature_guid().find(guid) {
                    origin.home = Some(CreaturePathPoint { x, y, z });
                    origins.creature_guid().update(origin);
                }
                patrol(
                    ctx,
                    &unit,
                    point,
                    if entry == DEFENDER { 3.0 } else { 5.0 },
                    true,
                );
            }
            10948..=10953 => wander(ctx, guid),
            _ => {}
        }
        Some(guid)
    }

    // The reference tests the phase at the instant each wave becomes due.
    // A failed check disables that wave, even if the phase changes later.
    fn period(&self, slot: usize) -> u64 {
        match slot {
            0 => 25,
            1 => 45,
            2 if self.phase == 2 => 35,
            3 if self.phase > 2 => 45,
            4 => 35,
            5 if self.phase > 4 => 45,
            6 => 5,
            _ => 0,
        }
    }

    fn wave(&mut self, ctx: &ReducerContext, go: &GameObject, slot: usize, now: u64) {
        let period = self.period(slot);
        if period == 0 {
            self.waves[slot] = 0;
            return;
        }
        self.waves[slot] = now + period * 1_000_000;
        if slot == 6 {
            for &guid in &self.summons {
                let Some(unit) =
                    living(ctx, guid).filter(|u| matches!(u.entry, CAPTAIN | DAVIL | BLOODLETTER))
                else {
                    continue;
                };
                if !crate::combat::is_engaged(ctx, guid)
                    && !world::leg_in_flight(
                        &unit,
                        ctx.db.game_creature_spline().guid().find(guid).as_ref(),
                        now,
                    )
                {
                    patrol(ctx, &unit, usize::from(ctx.random::<u8>() % 4), 5.0, false);
                }
            }
            return;
        }
        let mut yelled = false;
        for j in 0..3 {
            let count = if matches!(slot, 0 | 2) {
                1 + ctx.random::<u8>() % 2
            } else {
                1
            };
            for _ in 0..count {
                let (entry, point) = match slot {
                    0 => (if ctx.random::<bool>() { 10951 } else { 10952 }, j),
                    1 => (DEFENDER, j + 4),
                    2 => (10953, j),
                    3 => (10949, j + 4),
                    4 => (BLOODLETTER, 3),
                    _ => (10950, j + 4),
                };
                let at = scatter(
                    ctx,
                    go.map_id,
                    POINTS[point],
                    if slot == 5 { 6.0 } else { 5.0 },
                );
                if let Some(guid) = self.summon(ctx, go, entry, at) {
                    if slot == 5 && !yelled {
                        say_by_guid(ctx, guid, 7347 + ctx.random::<u32>() % 8);
                        yelled = true;
                    }
                }
            }
        }
    }

    fn phase(&mut self, ctx: &ReducerContext, go: &GameObject, now: u64) -> Option<()> {
        let delay = match self.phase {
            0 => {
                let first = self.summon(ctx, go, DEFENDER, POINTS[7])?;
                say_by_guid(ctx, first, 7358);
                self.phase = 1;
                120_000 + ctx.random::<u64>() % 60_001
            }
            1 => {
                self.davil = self.summon(ctx, go, DAVIL, POINTS[7])?;
                say_by_guid(ctx, self.davil, 7343);
                self.phase = 2;
                self.waves[2] = now + 4_000_000;
                self.waves[3] = now + 6_000_000;
                self.waves[6] = now + 10_000_000;
                60_000
            }
            2 => {
                let davil = living(ctx, self.davil)?;
                if self.horgus != 0 {
                    say_by_guid(ctx, self.davil, 7346);
                    0
                } else {
                    let p = world::position(ctx, &davil);
                    self.horgus = self.summon(
                        ctx,
                        go,
                        HORGUS,
                        scatter(ctx, go.map_id, [p.x, p.y, p.z], 6.0),
                    )?;
                    crate::combat::arm_creature_engagement(ctx, self.horgus, self.davil, false);
                    say_by_guid(ctx, self.horgus, 7344);
                    3000
                }
            }
            3 if living(ctx, self.davil).is_some() => {
                say_by_guid(ctx, self.davil, 7227);
                let _ = mobility::force_despawn(ctx, self.davil, 2000);
                10_000
            }
            3 => {
                self.captain = self.summon(ctx, go, CAPTAIN, POINTS[7])?;
                say_by_guid(ctx, self.captain, 7355);
                self.phase = 4;
                self.waves[4] = now + 4_000_000;
                self.waves[5] = now + 6_000_000;
                300_000 + ctx.random::<u64>() % 50_001
            }
            4 => {
                let captain = living(ctx, self.captain)?;
                let p = world::position(ctx, &captain);
                let at = [p.x, p.y, p.z];
                if self.marduk == 0 {
                    self.marduk =
                        self.summon(ctx, go, MARDUK, scatter(ctx, go.map_id, at, 10.0))?;
                    say_by_guid(ctx, self.marduk, 7471);
                    5000
                } else {
                    living(ctx, self.marduk)?;
                    self.phase = 5;
                    // The timer is off the queue during this scripted death.
                    crate::combat::kill_creature(ctx, self.captain, Some(self.marduk));
                    self.corrupted = self.summon(ctx, go, CORRUPTED, at)?;
                    say_by_guid(ctx, self.corrupted, 7357);
                    0
                }
            }
            _ => 0,
        };
        self.next_phase = if delay == 0 { 0 } else { now + delay * 1000 };
        Some(())
    }

    pub(super) fn advance(mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        self.summons.retain(|&guid| living(ctx, guid).is_some());
        for slot in 0..self.waves.len() {
            if self.waves[slot] != 0 && self.waves[slot] <= now {
                self.wave(ctx, go, slot, now);
            }
        }
        if self.next_phase != 0 && self.next_phase <= now && self.phase(ctx, go, now).is_none() {
            self.cleanup(ctx, go);
            let _ = super::remove_from_script(ctx, go);
            return;
        }
        self.schedule(ctx, go.guid);
    }

    fn death(&mut self, guid: u64, now: u64) -> Option<u32> {
        if guid == 0 {
            return None;
        }
        if guid == self.horgus && self.phase == 2 {
            self.phase = 3;
            self.next_phase = now + 8_000_000;
            Some(7368)
        } else if guid == self.davil && self.phase < 3 {
            Some(7366)
        } else if guid == self.captain && self.phase < 5 {
            Some(7369)
        } else if guid == self.corrupted {
            Some(7407)
        } else {
            None
        }
    }

    pub(super) fn cleanup(&self, ctx: &ReducerContext, go: &GameObject) {
        for &guid in &self.summons {
            if let Some(unit) = living(ctx, guid) {
                let delay = if matches!(unit.entry, DAVIL | CAPTAIN | HORGUS | MARDUK | CORRUPTED) {
                    0
                } else {
                    5000
                };
                let _ = mobility::force_despawn(ctx, guid, delay);
            }
        }
        for betrayer in ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(10947u32)
            .filter(|u| {
                let at = world::position(ctx, u);
                u.map_id == go.map_id
                    && u.instance_id == go.instance_id
                    && !u.dead
                    && (at.x - go.x).hypot(at.y - go.y).hypot(at.z - go.z) < 150.0
            })
        {
            let _ = mobility::force_despawn(ctx, betrayer.guid, 0);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, guid: u64, entry: u32) {
    if !matches!(entry, DAVIL | CAPTAIN | HORGUS | CORRUPTED) {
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
    let ObjectAction::Darrowshire(battle) = &mut timer.action else {
        return;
    };
    let Some(go) = ctx.db.game_gameobject().guid().find(timer.go_guid) else {
        return;
    };
    let Some(line) = battle.death(guid, now_micros(ctx)) else {
        return;
    };
    if let Some(defender) = nearby_creature(ctx, &go, DEFENDER, 100.0) {
        say_by_guid(ctx, defender, line);
    }
    if entry == HORGUS {
        timer.due_micros = battle.deadline();
        timers.go_guid().update(timer);
        return;
    }
    if entry == CORRUPTED {
        battle.summon(ctx, &go, JOSEPH, POINTS[7]);
        battle.summon(ctx, &go, CROKFORD, [1465.43, -3678.48, 78.0816]);
    }
    // Removing the bundle also cleans up its troops. The two witnesses have
    // their own lifetimes and are deliberately absent from the cleanup list.
    let _ = super::remove_from_script(ctx, &go);
}

#[test]
fn darrowshire_advances_only_on_its_own_horgus_and_protects_the_scripted_corruption() {
    let mut battle = Battle::new(10, 57);
    assert_eq!(battle.deadline(), 6_000_010);
    assert_eq!(&battle.waves[..2], &[15_000_010, 17_000_010]);
    battle.phase = 2;
    battle.davil = 100;
    battle.horgus = 101;
    assert_eq!((battle.period(2), battle.period(3)), (35, 0));
    assert_eq!(battle.death(100, 0), Some(7366));
    assert_eq!(battle.death(102, 0), None);
    assert_eq!(battle.death(101, 10), Some(7368));
    assert_eq!((battle.phase, battle.deadline()), (3, 8_000_010));
    assert_eq!(battle.death(100, 0), None);
    assert_eq!(battle.period(2), 0);
    battle.phase = 4;
    battle.captain = 102;
    assert_eq!(battle.period(5), 0);
    assert_eq!(battle.death(102, 0), Some(7369));
    battle.phase = 5;
    battle.corrupted = 103;
    assert_eq!(battle.death(102, 0), None);
    assert_eq!(battle.death(103, 0), Some(7407));
}
