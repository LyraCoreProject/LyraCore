//! vmangos d9173eca onyxias_lair/{boss_onyxia,instance_onyxia_lair}.cpp.
use super::{
    ai::hp_pct_below,
    eventai::{
        self,
        mobility::{self, SummonDespawn},
    },
    leg, place_temporary_summon,
    presentation::apply_relay_stand_state,
    SummonLocation, TickScope,
};
use crate::combat::reach::{bounding_radius, in_melee_reach, MeleeBody};
use crate::encounter::{
    self, dungeons::dialogue::say_by_guid, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED,
};
use crate::spell::{
    self,
    CreatureSpellStartMode::{self, Direct, Triggered},
};
use crate::{game_melee_attack, game_world_entity, threat, time, world, GameObject, WorldEntity};
use spacetimedb::{log, table, ReducerContext, SpacetimeType, Table};

const MAP: u32 = 249;
const BOSS: u32 = 10184;
const WHELP: u32 = 11262;
const WARDER: u32 = 12129;
const HOVER: u32 = 17131;
const ROAR: u32 = 18431;
type Point = (f32, f32, f32);
const PITS: [Point; 2] = [(-30.127, -254.463, -89.440), (-30.817, -177.106, -89.258)];
// Clockwise from north-east. The breath spell is chosen at departure.
const FLIGHT: [(Point, u32); 8] = [
    ((10.2191, -247.912, -65.896), 18617),
    ((-31.4963, -250.123, -65.1278), 18576),
    ((-63.5156, -240.096, -65.477), 18564),
    ((-65.8444, -213.809, -65.2985), 18351),
    ((-58.2509, -189.020, -65.790), 18596),
    ((-33.5561, -182.682, -65.9457), 18609),
    ((6.8951, -180.246, -65.896), 18584),
    ((22.8763, -217.152, -65.0548), 17086),
];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnyxiaPhase {
    Sleeping,
    Ground,
    Departing,
    Lifting,
    Air,
    Landing,
    Touchdown,
    Final,
}

#[table(
    accessor = game_onyxia,
    name = "volatile_game_onyxia",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Onyxia {
    #[primary_key]
    pub creature_guid: u64,
    #[unique]
    pub instance_id: u64,
    pub due_ms: u64,
    pub phase: OnyxiaPhase,
    // Ordered as in PhaseOne, rearmed on return to ground combat.
    pub ground: Vec<u64>,
    pub leash: u64,
    pub recall: u64,
    pub waypoint: u8,
    pub arrival: u64,
    pub movement: u64,
    pub breath: u64,
    pub fireball: u64,
    // The wave and roar countdowns pause through landing.
    pub wave: u64,
    pub pair: u64,
    pub remaining: u8,
    pub roar: u64,
}
crate::outside_table_catalog!(game_onyxia);

fn boss(unit: &WorldEntity) -> bool {
    unit.map_id == MAP && unit.instance_id != 0 && unit.entry == BOSS
}

pub(crate) fn holds_attacks(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    boss(unit)
        && ctx
            .db
            .game_onyxia()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|r| {
                !matches!(
                    r.phase,
                    OnyxiaPhase::Sleeping | OnyxiaPhase::Ground | OnyxiaPhase::Final
                )
            })
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_onyxia().creature_guid().delete(guid);
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_onyxia().instance_id().delete(instance);
}

fn record(ctx: &ReducerContext, instance: u64, state: u8) {
    encounter::set_encounter_state(ctx, instance, BOSS, state)
        .expect("Onyxia is outside reserved encounter IDs");
}

pub(crate) fn data(ctx: &ReducerContext, instance: u64, field: u32) -> Option<u32> {
    (field == 0 && instance != 0 && crate::instance::run_is_live(ctx, instance, MAP)).then(|| {
        match encounter::get_encounter_state(ctx, instance, BOSS) {
            ENCOUNTER_DONE => 3,
            ENCOUNTER_IN_PROGRESS => 1,
            _ => 0,
        }
    })
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    clear(ctx, unit.instance_id);
    set_flight(ctx, unit.guid, false);
    spell::strip_spell_auras(ctx, unit.guid, &[HOVER]);
    let _ = apply_relay_stand_state(ctx, unit.guid, 3);
    record(ctx, unit.instance_id, ENCOUNTER_NOT_STARTED);
    ctx.db.game_onyxia().insert(Onyxia::sleeping(
        unit.guid,
        unit.instance_id,
        time::now_ms(ctx),
    ));
}

pub(crate) fn died(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) {
        clear(ctx, unit.instance_id);
        record(ctx, unit.instance_id, ENCOUNTER_DONE);
    }
}

pub(crate) fn slay(ctx: &ReducerContext, killer: &WorldEntity) {
    if boss(killer) && ctx.random::<u32>().is_multiple_of(2) {
        say_by_guid(ctx, killer.guid, 8287);
    }
}

fn nearby(ctx: &ReducerContext, unit: &WorldEntity, entry: u32) -> Vec<u64> {
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((MAP, unit.instance_id))
        .filter(|u| {
            u.entry == entry
                && (entry != WARDER || u.dead)
                && world::distance_sq(ctx, unit, u) <= 200.0 * 200.0
        })
        .map(|u| u.guid)
        .collect()
}

pub(crate) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && !unit.dead {
        reset(ctx, unit);
        for guid in nearby(ctx, unit, WHELP) {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
    }
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    if unit.entry == WHELP {
        eventai::start_zone_combat(ctx, unit.guid);
        return;
    }
    if !boss(unit)
        || encounter::get_encounter_state(ctx, unit.instance_id, BOSS) == ENCOUNTER_IN_PROGRESS
    {
        return;
    }
    let now = time::now_ms(ctx);
    let mut row = Onyxia::sleeping(unit.guid, unit.instance_id, now);
    row.phase = OnyxiaPhase::Ground;
    row.due_ms = now;
    row.arm_ground(ctx, now);
    clear(ctx, unit.instance_id);
    ctx.db.game_onyxia().insert(row);
    record(ctx, unit.instance_id, ENCOUNTER_IN_PROGRESS);
    let _ = apply_relay_stand_state(ctx, unit.guid, 0);
    say_by_guid(ctx, unit.guid, 8286);
    eventai::start_zone_combat(ctx, unit.guid);
    for guid in nearby(ctx, unit, WARDER) {
        let _ = mobility::respawn(ctx, MAP, unit.instance_id, guid, false);
    }
}

fn spawner(map: u32, instance: u64, entry: u32) -> bool {
    map == MAP && instance != 0 && entry == 176510
}

pub(crate) fn created(ctx: &ReducerContext, go: &GameObject) {
    if !spawner(go.map_id, go.instance_id, go.template_entry) {
        return;
    }
    spell::cast::object::summon(ctx, go, 17646);
}

fn cast(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    id: u32,
    target: u64,
    mode: CreatureSpellStartMode,
) -> bool {
    spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id: id,
            mode,
            target: spell::CreatureSpellTarget::Unit(target),
            // PhaseThree passes true to DoCastSpellIfCan (CF_INTERRUPT_PREVIOUS).
            // The initial landing roar uses a triggered CastSpell instead.
            interrupt_previous: id == ROAR && mode == Direct,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_ok()
}

fn summon(ctx: &ReducerContext, unit: &WorldEntity, (x, y, z): Point, lifetime_ms: u32) -> bool {
    let guid = match place_temporary_summon(
        ctx,
        unit,
        WHELP,
        SummonLocation {
            x,
            y,
            z,
            orientation: 0.0,
            lifetime_ms,
            despawn: SummonDespawn::TimedOrCorpse,
        },
    ) {
        Ok(guid) => guid,
        Err(e) => {
            log::warn!("Onyxia {} could not summon whelp: {e}", unit.guid);
            return false;
        }
    };
    let targets: Vec<_> = threat::ranked(ctx, unit.guid)
        .into_iter()
        .filter_map(|(id, _)| ctx.db.game_world_entity().guid().find(id))
        .filter(|u| !u.dead && !crate::combat::is_totem(ctx, u))
        .collect();
    if !targets.is_empty() {
        let target = targets[ctx.random::<u32>() as usize % targets.len()].guid;
        threat::add_threat(ctx, guid, target, 0);
        crate::combat::answer_creature_help(ctx, guid, target);
    }
    true
}

const DEPART: u32 = 20;
const LAND: u32 = 21;
const FLY_FLAGS: u32 =
    lyracore_shared::movement_flags::LEVITATING | lyracore_shared::movement_flags::FLYING;

fn set_flight(ctx: &ReducerContext, guid: u64, flying: bool) {
    if let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) {
        let flags = if flying {
            actor.movement_flags | FLY_FLAGS
        } else {
            actor.movement_flags & !FLY_FLAGS
        };
        if flags != actor.movement_flags {
            actor.movement_flags = flags;
            actor.update(ctx);
        }
    }
}

fn travel(ctx: &ReducerContext, unit: &WorldEntity, to: Point, speed: f32, point: u32) -> u64 {
    use lyracore_shared::movement_path;
    let Some(mut mover) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(unit.guid)
        .filter(|u| !u.dead)
    else {
        return time::now_ms(ctx);
    };
    mover.target_guid = 0;
    leg::place_where_rendered(ctx, &mut mover);
    let from = world::position(ctx, &mover).point();
    let flying = point != DEPART;
    // LANDING_FLIGHT is the only MovePoint without MOVE_PATHFINDING.
    let path = (point != LAND)
        .then(|| leg::route_to(ctx, &mover, to, if flying { 0x48 } else { 0 }))
        .flatten();
    let distance = path.as_ref().map_or_else(
        || movement_path::distance(from, to),
        |p| movement_path::length(from, p),
    );
    let ms = (distance * 1000. / speed).ceil().max(1.) as u32;
    let mut course = match path {
        Some(points) => leg::path_course(ctx, mover.map_id, &points, ms, true),
        None => leg::Course::straight(to, ms, true),
    };
    if flying {
        course = course.flying(true).authored_path();
    }
    leg::start(
        ctx,
        mover,
        course.inform_on_landing(point).held_until_landed(true),
    );
    time::now_ms(ctx) + u64::from(ms)
}

fn transition_point(phase: OnyxiaPhase) -> Option<u32> {
    match phase {
        OnyxiaPhase::Departing => Some(DEPART),
        OnyxiaPhase::Landing => Some(LAND),
        _ => None,
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if !boss(unit) || unit.dead {
        return;
    }
    let table = ctx.db.game_onyxia();
    let Some(mut row) = table.creature_guid().find(unit.guid) else {
        return;
    };
    if transition_point(row.phase) == Some(point) {
        row.finish_transition(ctx, unit, time::now_ms(ctx));
    } else if row.phase == OnyxiaPhase::Air && point == u32::from(row.waypoint) {
        row.arrival = 0;
        if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(unit.guid) {
            if let Some(mut actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
                actor.target_guid = attack.target_guid;
                actor.update(ctx);
            }
        }
    } else {
        return;
    }
    table.creature_guid().update(row);
}

fn recall(ctx: &ReducerContext, victim: &WorldEntity) {
    const CENTER: [f32; 4] = [-12.866907, -216.626, -88.05781, 0.];
    if victim.is_player() {
        let _ = world::leap(ctx, victim.guid, MAP, victim.instance_id, CENTER);
    } else if let Some(mut actor) = ctx.db.game_world_entity().guid().find(victim.guid) {
        actor
            .place(CENTER[0], CENTER[1], CENTER[2], world::MoveClock::Unchanged)
            .unexplored();
        actor.turn(CENTER[3]);
        actor.leg_ends_ms = 0;
        let moved = actor.update(ctx);
        leg::park(ctx, &moved);
    }
}

fn face(ctx: &ReducerContext, guid: u64, angle: f32) -> Option<WorldEntity> {
    let mut unit = ctx.db.game_world_entity().guid().find(guid)?;
    unit.target_guid = 0;
    leg::face(ctx, &mut unit, angle);
    Some(unit.update(ctx))
}

fn roll(ctx: &ReducerContext, min: u64, max: u64) -> u64 {
    min + ctx.random::<u64>() % (max - min + 1)
}

fn reduce(ctx: &ReducerContext, creature_guid: u64, source_guid: u64, percent: i32) {
    threat::scale_selected_threat(
        ctx,
        threat::ScaleSelectedThreat {
            creature_guid,
            source_guid,
            percent,
        },
    );
}

fn flight_choice(point: u8, roll: u32) -> (u8, Option<u32>) {
    match roll {
        0..=34 => ((point + 1) % 8, None),
        35..=69 => ((point + 7) % 8, None),
        _ => ((point + 4) % 8, Some(FLIGHT[point as usize].1)),
    }
}

impl Onyxia {
    fn sleeping(creature_guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            due_ms: now + 5000,
            phase: OnyxiaPhase::Sleeping,
            ground: Vec::new(),
            leash: now + 5000,
            recall: now + 5000,
            waypoint: 7,
            arrival: 0,
            movement: 0,
            breath: 0,
            fireball: 0,
            wave: 0,
            pair: 0,
            remaining: 16,
            roar: 0,
        }
    }

    fn arm_ground(&mut self, ctx: &ReducerContext, now: u64) {
        let landed = self.phase == OnyxiaPhase::Final;
        self.ground = vec![
            now + roll(ctx, 10000, if landed { 15000 } else { 20000 }),
            now + roll(ctx, 2000, 5000),
            now + roll(ctx, 10000, 20000),
            now + if landed {
                roll(ctx, 10000, 20000)
            } else {
                roll(ctx, 15000, 25000)
            },
            now + 5000,
        ];
    }

    fn delay(&mut self, now: u64, delay: u64) {
        for t in &mut self.ground {
            *t = (*t).max(now + delay + 150);
        }
    }

    fn ground(&mut self, ctx: &ReducerContext, unit: &WorldEntity, victim: &WorldEntity, now: u64) {
        if self.phase == OnyxiaPhase::Final {
            if now > self.roar && cast(ctx, unit, ROAR, unit.guid, Direct) {
                self.roar = now + roll(ctx, 15000, 30000);
                self.delay(now, 2000);
            }
            if now > self.wave {
                summon(ctx, unit, PITS[ctx.random::<u32>() as usize % 2], 120000);
                self.wave = now + roll(ctx, 1000, 10000);
            }
        }
        for (i, (id, min, max, delay)) in [
            (18435, 10000, 20000, 2000),
            (19983, 2000, 5000, 0),
            (18500, 15000, 30000, 1500),
            (19633, 15000, 30000, 1500),
            (15847, 3500, 3500, 0),
        ]
        .into_iter()
        .enumerate()
        {
            if now <= self.ground[i] || spell::is_non_melee_spell_casting(ctx, unit.guid) {
                continue;
            }
            if matches!(id, 18500 | 19633)
                && !in_melee_reach(&MeleeBody::of(ctx, unit), &MeleeBody::of(ctx, victim))
            {
                continue;
            }
            let target = if id == 15847 { unit.guid } else { victim.guid };
            if cast(ctx, unit, id, target, Direct) {
                if id == 19633 {
                    reduce(ctx, unit.guid, target, -25);
                }
                if delay > 0 {
                    self.delay(now, delay);
                }
                self.ground[i] = now + roll(ctx, min, max);
            }
        }
    }

    fn airborne(&mut self, ctx: &ReducerContext, unit: &WorldEntity, victim: u64, now: u64) {
        if now > self.movement {
            spell::interrupt_non_melee_spells(ctx, unit.guid, 0);
            let (point, spell) = flight_choice(self.waypoint, ctx.random::<u32>() % 100);
            self.waypoint = point;
            if let Some(id) = spell {
                say_by_guid(ctx, unit.guid, 7213);
                cast(ctx, unit, id, unit.guid, Triggered);
                let at = world::position(ctx, unit);
                let (x, y, _) = FLIGHT[point as usize].0;
                let _ = face(ctx, unit.guid, (y - at.y).atan2(x - at.x));
                self.breath = now + 5000;
                self.movement = now + roll(ctx, 20000, 25000);
                self.fireball = now + 10000;
            } else {
                self.arrival = travel(ctx, unit, FLIGHT[point as usize].0, 9.0, u32::from(point));
                self.movement = now + roll(ctx, 15000, 25000);
                self.fireball = now + 5000;
            }
        }
        if self.breath != 0 && now >= self.breath {
            self.arrival = travel(
                ctx,
                unit,
                FLIGHT[self.waypoint as usize].0,
                21.0,
                u32::from(self.waypoint),
            );
            for id in [22191, 22197] {
                cast(ctx, unit, id, unit.guid, Triggered);
            }
            self.breath = 0;
        }
        if now > self.fireball
            && self.movement > now + 3500
            && self.stopped(now)
            && !spell::is_non_melee_spell_casting(ctx, unit.guid)
            && cast(ctx, unit, 18392, victim, Direct)
        {
            reduce(ctx, unit.guid, victim, -100);
            self.fireball = now + 3000;
        }
        self.whelps(
            now,
            |pit| summon(ctx, unit, pit, 300000),
            || roll(ctx, 5, 7) as u8,
        );
    }

    // The reference counts successful summons but always finishes both sides of a pair.
    fn whelps(
        &mut self,
        now: u64,
        mut spawn: impl FnMut(Point) -> bool,
        next: impl FnOnce() -> u8,
    ) {
        if now > self.wave {
            if self.pair == 0 {
                self.pair = now + 1000;
            } else if now > self.pair {
                for pit in PITS {
                    if spawn(pit) {
                        self.remaining = self.remaining.saturating_sub(1);
                    }
                }
                self.pair = now + 1000;
                if self.remaining == 0 {
                    self.remaining = next();
                    self.wave = now + 30000;
                    self.pair = 0;
                }
            }
        }
    }

    fn stopped(&self, now: u64) -> bool {
        self.breath == 0 && now >= self.arrival
    }

    fn transition(&self, hp: u32, max: u32, now: u64) -> Option<OnyxiaPhase> {
        use OnyxiaPhase::*;
        match self.phase {
            Ground if hp_pct_below(hp, max, 65) => Some(Departing),
            Air if hp_pct_below(hp, max, 40) && self.stopped(now) => Some(Landing),
            _ => None,
        }
    }

    fn finish_transition(&mut self, ctx: &ReducerContext, unit: &WorldEntity, now: u64) {
        use OnyxiaPhase::*;
        let guid = unit.guid;
        set_flight(ctx, guid, self.phase == Departing);

        let landing = self.phase == Landing;
        if let Some(facing) = face(ctx, guid, 0.0) {
            let _ = super::rest::play_emote(ctx, facing, if landing { 293 } else { 254 }, 0);
        }
        if landing {
            cast(ctx, unit, ROAR, guid, Triggered);
            self.roar = roll(ctx, 15000, 30000);
        }
        self.phase = if landing { Touchdown } else { Lifting };
        self.due_ms = now + 1000;
        self.arrival = 0;
    }

    fn fight(&mut self, ctx: &ReducerContext, unit: &WorldEntity, victim: &WorldEntity, now: u64) {
        use OnyxiaPhase::*;
        let guid = unit.guid;
        self.due_ms = now;
        if matches!(self.phase, Ground | Air | Final) {
            if now > self.leash {
                self.leash = now + 3500;
                if world::position(ctx, unit).x < -95.0 {
                    crate::combat::swing::evade(ctx, guid);
                    return;
                }
            }
            if now > self.recall {
                self.recall = now + 3000;
                let at = world::position(ctx, unit);
                let target = world::position(ctx, victim);
                let far = if self.phase == Air {
                    now >= self.arrival && target.x < -105.0
                } else {
                    (target.x - at.x).hypot(target.y - at.y)
                        > 90.0 + bounding_radius(ctx, unit) + bounding_radius(ctx, victim)
                };
                if far {
                    recall(ctx, victim);
                }
            }
        }
        if let Some(phase) = self.transition(unit.health, unit.max_health, now) {
            self.phase = phase;
            spell::interrupt_non_melee_spells(ctx, guid, 0);
            let to = if phase == Departing {
                say_by_guid(ctx, unit.guid, 8288);
                (-57.75064, -215.61008, -85.09473)
            } else {
                threat::scale_all_threat(
                    ctx,
                    threat::ScaleAllThreat {
                        creature_guid: guid,
                        percent: -100,
                    },
                );
                say_by_guid(ctx, unit.guid, 8290);
                spell::strip_spell_auras(ctx, guid, &[HOVER]);
                self.wave = self.wave.saturating_sub(now);
                if world::position(ctx, unit).x < -40.0 {
                    (-59.895, -214.876, -84.855)
                } else {
                    (-8.86, -212.752, -88.542)
                }
            };
            travel(ctx, unit, to, 9., transition_point(phase).unwrap());
            self.due_ms = now + 60_000;
            return;
        }
        match self.phase {
            Ground | Final => self.ground(ctx, unit, victim, now),
            Departing | Landing => self.finish_transition(ctx, unit, now),
            Lifting | Touchdown if self.arrival == 0 => {
                let to = if self.phase == Lifting {
                    (-57.204933, -215.59215, -85.15693)
                } else {
                    (-8.860, -212.752, -87.482)
                };
                self.arrival = travel(ctx, unit, to, 9.0, 0);
                self.due_ms = now + 2000;
            }
            Lifting => {
                cast(ctx, unit, HOVER, guid, Triggered);
                self.phase = Air;
                self.arrival = travel(ctx, unit, FLIGHT[7].0, 9.0, 7);
                self.movement = now + 20000;
                self.fireball = now + 3000;
                self.wave = now + 5000;
            }
            Air => self.airborne(ctx, unit, victim.guid, now),
            Touchdown => {
                self.phase = Final;
                self.arm_ground(ctx, now);
                self.wave += now;
                self.roar += now;
            }
            Sleeping => {}
        }
    }
}

fn wake(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.in_combat() || eventai::movement::returning_home(ctx, unit.guid) {
        return;
    }
    let reach = 58.0 + bounding_radius(ctx, unit);
    if let Some(player) = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((MAP, unit.instance_id))
        .filter(|p| {
            p.is_player()
                && !p.dead
                && !p.godmode
                && world::distance_sq(ctx, unit, p) < (reach + bounding_radius(ctx, p)).powi(2)
                && crate::combat::may_harm(ctx, unit, p)
        })
        .min_by_key(|p| p.guid)
    {
        spell::break_stealth(ctx, player.guid);
        crate::combat::answer_creature_help(ctx, unit.guid, player.guid);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_onyxia();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let units = ctx.db.game_world_entity();
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            rows.creature_guid().delete(guid);
            continue;
        };
        if row.phase == OnyxiaPhase::Sleeping {
            row.due_ms = now + 1000;
            rows.creature_guid().update(row);
            wake(ctx, &unit);
            continue;
        }
        if !crate::combat::is_engaged(ctx, guid) {
            evade(ctx, &unit);
            continue;
        }
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == unit.instance_id)
        else {
            continue;
        };
        row.fight(ctx, &unit, &victim, now);
        // Cast and evade callbacks can end the encounter during this update.
        if encounter::get_encounter_state(ctx, row.instance_id, BOSS) == ENCOUNTER_IN_PROGRESS {
            if (row.phase == OnyxiaPhase::Air && row.stopped(now))
                || row.phase == OnyxiaPhase::Final
            {
                if let Some(mut current) = units
                    .guid()
                    .find(guid)
                    .filter(|u| !u.dead && u.target_guid == 0)
                {
                    current.target_guid = victim.guid;
                    current.update(ctx);
                }
            }
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use OnyxiaPhase::*;

    #[test]
    fn crossing_both_thresholds_still_requires_takeoff_and_a_stationary_air_phase() {
        let mut row = Onyxia::sleeping(1, 2, 0);
        row.phase = Ground;
        assert_eq!(row.transition(65, 100, 0), None);
        assert_eq!(row.transition(39, 100, 0), Some(Departing));
        row.phase = Lifting;
        assert_eq!(row.transition(39, 100, 0), None);
        row.phase = Air;
        row.arrival = 500;
        assert_eq!(row.transition(39, 100, 499), None);
        assert_eq!(row.transition(40, 100, 500), None);
        row.breath = 1000;
        assert_eq!(row.transition(39, 100, 1000), None);
        row.breath = 0;
        assert_eq!(row.transition(39, 100, 1000), Some(Landing));
        row.phase = Final;
        assert_eq!(row.transition(20, 100, 1001), None);
    }

    #[test]
    fn breath_uses_the_departure_spell_and_crosses_to_the_opposite_point() {
        assert_eq!(flight_choice(7, 34), (0, None));
        assert_eq!(flight_choice(0, 35), (7, None));
        assert_eq!(flight_choice(7, 69), (6, None));
        assert_eq!(flight_choice(7, 70), (3, Some(17086)));
        assert_eq!(flight_choice(3, 99), (7, Some(18351)));
    }

    #[test]
    fn a_ground_cast_delays_only_imminent_spells() {
        let mut row = Onyxia::sleeping(1, 2, 0);
        row.ground = vec![50, 500, 2500, 5000, 7000];
        row.delay(500, 2000);
        assert_eq!(row.ground, [2650, 2650, 2650, 5000, 7000]);
    }

    #[test]
    fn a_wave_counts_successes_and_finishes_both_pits_before_the_thirty_second_pause() {
        let mut row = Onyxia::sleeping(1, 2, 0);
        row.wave = 5000;
        row.whelps(5001, |_| panic!(), || panic!());
        assert_eq!(row.pair, 6001);
        row.whelps(6002, |pit| pit == PITS[0], || panic!());
        assert_eq!(row.remaining, 15);
        let mut count = 0;
        for pair in 1..=8 {
            row.whelps(
                6002 + pair * 1001,
                |_| {
                    count += 1;
                    true
                },
                || 5,
            );
        }
        assert_eq!(count, 16);
        assert_eq!((row.remaining, row.pair, row.wave), (5, 0, 44010));
    }

    #[test]
    fn only_a_created_spawner_in_a_lair_run_summons() {
        assert!(spawner(249, 1, 176510));
        assert!(!spawner(249, 0, 176510));
        assert!(!spawner(249, 1, 176511));
        assert!(!spawner(1, 1, 176510));
    }
}

#[test]
fn flight_informs_distinguish_liftoff_and_landing_from_the_eight_air_points() {
    assert_eq!(transition_point(OnyxiaPhase::Departing), Some(20));
    assert_eq!(transition_point(OnyxiaPhase::Landing), Some(21));
    assert_eq!(transition_point(OnyxiaPhase::Air), None);
    assert_eq!(FLY_FLAGS, 0x01000400);
    for (i, (_, spell)) in FLIGHT.iter().enumerate() {
        assert_eq!(
            flight_choice(i as u8, 99),
            (((i + 4) % 8) as u8, Some(*spell))
        );
    }
}
