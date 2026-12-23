//! vMaNGOS d9173eca boss_sapphiron.cpp. MovementInform starts the flight clock.
//! Each Blizzard keeps its own target history and can outlive a ground phase.
use super::*;
use crate::creatures::eventai::{IdleMovementIntent, RandomMovementIntent};
use crate::creatures::tick::game_creature_spline;
use crate::{game_melee_attack, game_threat, world};
use spacetimedb::SpacetimeType;

pub(crate) const ENTRY: u32 = 15989;
pub(crate) const BLIZZARD: u32 = 16474;
pub(crate) const ID: u32 = key(MAP, 13);
const LIFTOFF: (f32, f32, f32) = (3521.3, -5237.56, 138.261);
const HOVER: u32 = 17131;
const FROST_AURA: u32 = 28529;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SapphironPhase {
    Ground,
    Moving,
    LiftOff,
    Bolts,
    BreathVisual,
    Breath,
    Land,
    Landing,
}

#[table(accessor = game_sapphiron, name = "volatile_game_sapphiron", scheduled(advance_sapphiron))]
pub struct Sapphiron {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub boss: u64,
    pub phase: SapphironPhase,
    pub due: u64,
    pub attempts: u8,
    pub frozen: Vec<u64>,
    pub buffet: u64,
    pub blizzard: u64,
    pub drain: u64,
    pub tail: u64,
    pub cleave: u64,
    pub berserk: u64,
}
crate::outside_table_catalog!(game_sapphiron);

#[table(
    accessor = game_sapphiron_blizzard,
    name = "volatile_game_sapphiron_blizzard",
    scheduled(advance_sapphiron_blizzard),
    index(accessor = by_instance, btree(columns = [instance])),
)]
pub struct SapphironBlizzard {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub guid: u64,
    pub instance: u64,
    pub previous: Vec<u64>,
}
crate::outside_table_catalog!(game_sapphiron_blizzard);

fn schedule(ctx: &ReducerContext, ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        Timestamp::from_micros_since_unix_epoch((ms * 1000) as i64),
    )
}

fn seconds(ctx: &ReducerContext, min: u64, max: u64) -> u64 {
    (min + ctx.random::<u64>() % (max - min + 1)) * 1000
}

fn trigger(ctx: &ReducerContext, unit: &WorldEntity, id: u32) -> bool {
    spell::cast_triggered(ctx, unit.guid, id, unit.level as u8, unit.guid).is_ok()
}

fn emote(ctx: &ReducerContext, guid: u64, id: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = crate::creatures::rest::play_emote(ctx, unit, id, 0);
    }
}

fn move_to(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32)) {
    let _ = leg::ScriptedMove {
        to,
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    }
    .start(ctx, guid);
}

fn clear_blocks(ctx: &ReducerContext, boss: &WorldEntity) {
    let at = world::position(ctx, boss);
    for block in
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((181247u32, MAP, boss.instance_id))
    {
        if (block.x - at.x).powi(2) + (block.y - at.y).powi(2) + (block.z - at.z).powi(2)
            <= 300.0 * 300.0
        {
            let _ = gameobject::remove_from_script(ctx, &block);
        }
    }
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_sapphiron().instance().delete(instance);
    ctx.db
        .game_sapphiron_blizzard()
        .by_instance()
        .delete(instance);
}

fn reset(ctx: &ReducerContext, boss: &WorldEntity) {
    let table = ctx.db.game_sapphiron();
    if let Some(mut timer) = table.instance().find(boss.instance_id) {
        table.scheduled_id().delete(timer.scheduled_id);
        timer.remove_buffet(ctx);
    }
    clear_blocks(ctx, boss);
    if !boss.dead {
        suspend_attacks(ctx, boss.guid, false);
        spell::strip_spell_auras(ctx, boss.guid, &[HOVER, FROST_AURA]);
    }
}

pub(crate) fn combat(ctx: &ReducerContext, boss: &WorldEntity, engaged: bool) {
    let instance = boss.instance_id;
    if instance == 0 || !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let state = get_encounter_state(ctx, instance, ID);
    if state == ENCOUNTER_DONE || boss.dead {
        return;
    }
    if !engaged {
        if state == ENCOUNTER_IN_PROGRESS {
            upsert_state_row(
                ctx,
                instance,
                ID,
                crate::encounter::ENCOUNTER_NOT_STARTED,
                0,
            );
            reset(ctx, boss);
        }
    } else if state != ENCOUNTER_IN_PROGRESS {
        upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, 0);
        Sapphiron::pull(instance, boss.guid, time::now_ms(ctx)).arm(ctx);
        trigger(ctx, boss, FROST_AURA);
    }
}

pub(crate) fn died(ctx: &ReducerContext, boss: &WorldEntity) {
    upsert_state_row(ctx, boss.instance_id, ID, ENCOUNTER_DONE, 0);
    reset(ctx, boss);
    super::frostwyrm_lair::sapphiron_done(ctx, boss);
    let _ = spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: boss.guid,
            caster_level: boss.level as u8,
            spell_id: 29357,
            mode: spell::CreatureSpellStartMode::Triggered,
            target: spell::CreatureSpellTarget::Unit(boss.guid),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::DeadCreatureCallback,
        },
    );
}

pub(crate) fn airborne(ctx: &ReducerContext, target: &WorldEntity) -> bool {
    use SapphironPhase::*;
    target.entry == ENTRY
        && target.map_id == MAP
        && target.instance_id != 0
        && ctx
            .db
            .game_sapphiron()
            .instance()
            .find(target.instance_id)
            .is_some_and(|fight| {
                fight.boss == target.guid
                    && matches!(fight.phase, Bolts | BreathVisual | Breath | Land)
            })
}

fn can_lift(health: u32, max: u32) -> bool {
    u64::from(health) * 10 > u64::from(max)
}

// ranked already limits sources to living units in this instance. Skip the tank
// before checking unit type, even if the top threat slot belongs to a pet.
fn candidates(
    ranked: Vec<(u64, i64)>,
    skip: usize,
    previous: &[u64],
) -> impl Iterator<Item = u64> + '_ {
    ranked
        .into_iter()
        .skip(skip)
        .map(|(guid, _)| guid)
        .filter(|guid| !previous.contains(guid))
}

fn player(
    ctx: &ReducerContext,
    boss: u64,
    skip: usize,
    previous: &[u64],
    eligible: impl Fn(&WorldEntity) -> bool,
) -> Option<WorldEntity> {
    let mut choices: Vec<_> = candidates(crate::threat::ranked(ctx, boss), skip, previous)
        .filter_map(|guid| ctx.db.game_world_entity().guid().find(guid))
        .filter(|unit| unit.is_player() && eligible(unit))
        .collect();
    (!choices.is_empty()).then(|| choices.swap_remove(ctx.random::<u32>() as usize % choices.len()))
}

impl Sapphiron {
    fn pull(instance: u64, boss: u64, now: u64) -> Self {
        Self {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(Timestamp::from_micros_since_unix_epoch(0)),
            instance,
            boss,
            phase: SapphironPhase::Ground,
            due: now + 40000,
            attempts: 0,
            frozen: Vec::new(),
            buffet: 0,
            blizzard: now + 10000,
            drain: now + 12000,
            tail: now + 12000,
            cleave: now + 5000,
            berserk: now + 900000,
        }
    }

    fn next(&self) -> u64 {
        let due = self.due.min(self.berserk);
        if self.phase == SapphironPhase::Ground {
            due.min(self.blizzard)
                .min(self.drain)
                .min(self.tail)
                .min(self.cleave)
        } else {
            due
        }
    }

    fn arm(mut self, ctx: &ReducerContext) {
        self.scheduled_id = 0;
        self.scheduled_at = schedule(ctx, self.next());
        ctx.db.game_sapphiron().insert(self);
    }

    fn remove_buffet(&mut self, ctx: &ReducerContext) {
        if self.buffet != 0 {
            let _ = mobility::force_despawn(ctx, std::mem::take(&mut self.buffet), 0);
        }
    }

    fn ground(&mut self, ctx: &ReducerContext, boss: &WorldEntity, now: u64) {
        if now >= self.blizzard {
            self.blizzard = u64::MAX;
            if let Some(target) = player(ctx, self.boss, 0, &[], |u| {
                !crate::auth::is_game_master(ctx, u.guid)
            }) {
                let at = world::position(ctx, &target);
                let angle = ctx.random::<f32>() * std::f32::consts::TAU;
                let location = SummonLocation {
                    x: at.x + 5.0 * angle.cos(),
                    y: at.y + 5.0 * angle.sin(),
                    z: 138.0,
                    orientation: 0.0,
                    lifetime_ms: 30000,
                    despawn: mobility::SummonDespawn::Timed,
                };
                self.blizzard = now
                    + if place_temporary_summon(ctx, boss, BLIZZARD, location).is_ok() {
                        20000
                    } else {
                        100
                    };
            }
        }
        if now >= self.drain {
            self.drain = now + if cast(ctx, boss, 28542) { 24000 } else { 100 };
        }
        if now >= self.tail {
            self.tail = now
                + if cast(ctx, boss, 15847) {
                    seconds(ctx, 7, 10)
                } else {
                    100
                };
        }
        if now >= self.cleave {
            let hit = ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(self.boss)
                .is_some_and(|attack| cast_at(ctx, boss, 19983, attack.target_guid));
            self.cleave = now + if hit { seconds(ctx, 5, 10) } else { 100 };
        }
    }

    fn approach(&mut self, ctx: &ReducerContext, now: u64) {
        // MovementInform is authoritative. Retry a stopped leg if it never reports arrival.
        let splines = ctx.db.game_creature_spline();
        if splines
            .guid()
            .find(self.boss)
            .is_none_or(|leg| leg.inform_point != Some(1))
        {
            move_to(ctx, self.boss, LIFTOFF);
        }
        self.due = splines
            .guid()
            .find(self.boss)
            .map_or(now, |leg| {
                leg.start_micros.div_ceil(1000) + u64::from(leg.dur_ms)
            })
            .max(now)
            + 1000;
    }

    fn after_bolt(&mut self, now: u64) {
        self.attempts += 1;
        if self.attempts == 5 {
            self.phase = SapphironPhase::BreathVisual;
            self.due = now + 1500;
        } else {
            self.due = now + 3500;
        }
    }

    fn breath_step(&mut self, now: u64, success: bool) {
        use SapphironPhase::*;
        let (phase, delay) = match (self.phase, success) {
            (BreathVisual, true) => (Breath, 500),
            (Breath, true) => (Land, 7000),
            (Land, true) => (Landing, 4000),
            (phase, _) => (phase, 100),
        };
        self.phase = phase;
        self.due = now + delay;
    }

    fn landed(&mut self, now: u64, delay: u64) {
        self.phase = SapphironPhase::Ground;
        self.due = now + delay;
        self.blizzard = now + 1000;
        self.drain = now + 3000;
        self.tail = now + 12000;
        self.cleave = now + 5000;
    }

    fn advance(&mut self, ctx: &ReducerContext, boss: &WorldEntity, now: u64) {
        use SapphironPhase::*;
        match self.phase {
            Ground => {
                self.due = u64::MAX;
                if can_lift(boss.health, boss.max_health) {
                    self.phase = Moving;
                    spell::interrupt_non_melee_spells(ctx, self.boss, 0);
                    suspend_attacks(ctx, self.boss, true);
                    crate::combat::stop_attack_for(ctx, self.boss);
                    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(self.boss) {
                        unit.target_guid = 0;
                        unit.update(ctx);
                    }
                    self.approach(ctx, now);
                }
            }
            Moving => self.approach(ctx, now),
            LiftOff => {
                let at = world::position(ctx, boss);
                let location = SummonLocation {
                    x: at.x,
                    y: at.y,
                    z: at.z,
                    orientation: 0.0,
                    lifetime_ms: 0,
                    despawn: mobility::SummonDespawn::Manual,
                };
                if let Ok(guid) = place_temporary_summon(ctx, boss, 17025, location) {
                    self.buffet = guid;
                    if let Some(wing) = ctx.db.game_world_entity().guid().find(guid) {
                        trigger(ctx, &wing, 29327);
                    }
                }
                // AttackStop on the attackers leaves the threat list intact.
                for attack in ctx.db.game_melee_attack().by_target().filter(&self.boss) {
                    if attack.ranged_spell_id == 0 {
                        crate::combat::stop_attack_for(ctx, attack.attacker_guid);
                    }
                }
                emote(ctx, self.boss, 254);
                trigger(ctx, boss, HOVER);
                self.phase = Bolts;
                self.attempts = 0;
                self.due = now + 6000;
            }
            Bolts => {
                if let Some(target) = player(ctx, self.boss, 0, &self.frozen, |_| true) {
                    self.frozen.push(target.guid);
                    let at = world::position(ctx, &target);
                    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(self.boss) {
                        leg::stop_facing(ctx, &mut unit, (at.x, at.y));
                        unit.update(ctx);
                    }
                    let _ =
                        spell::cast_triggered(ctx, self.boss, 28522, boss.level as u8, target.guid);
                }
                self.after_bolt(now);
            }
            BreathVisual => {
                self.remove_buffet(ctx);
                self.breath_step(now, trigger(ctx, boss, 30101));
            }
            Breath => {
                self.breath_step(now, cast(ctx, boss, 28524));
            }
            Land => {
                self.frozen.clear();
                self.breath_step(now, !spell::is_non_melee_spell_casting(ctx, self.boss));
                if self.phase == Land {
                    return;
                }
                spell::strip_spell_auras(ctx, self.boss, &[HOVER]);
                emote(ctx, self.boss, 293);
            }
            Landing => {
                clear_blocks(ctx, boss);
                suspend_attacks(ctx, self.boss, false);
                self.landed(now, seconds(ctx, 50, 70));
                crate::creatures::cycle::reselect_victim(ctx, self.boss);
            }
        }
    }
}

#[reducer]
pub fn advance_sapphiron(ctx: &ReducerContext, timer: Sapphiron) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut timer = timer;
    if !ctx
        .db
        .game_sapphiron()
        .scheduled_id()
        .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MAP)
        || get_encounter_state(ctx, timer.instance, ID) != ENCOUNTER_IN_PROGRESS
    {
        return;
    }
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.boss)
        .filter(|u| {
            !u.dead && u.entry == ENTRY && u.instance_id == timer.instance && u.map_id == MAP
        })
    else {
        return;
    };
    if !ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&boss.guid)
        .any(|row| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(row.source_guid)
                .is_some_and(|u| !u.dead && u.instance_id == timer.instance && u.map_id == MAP)
        })
    {
        timer.remove_buffet(ctx);
        combat(ctx, &boss, false);
        return;
    }
    if !spell::has_aura(ctx, boss.guid, FROST_AURA) {
        trigger(ctx, &boss, FROST_AURA);
    }
    let now = time::now_ms(ctx);
    if now >= timer.due {
        timer.advance(ctx, &boss, now);
    }
    if timer.phase == SapphironPhase::Ground {
        timer.ground(ctx, &boss, now);
    }
    if now >= timer.berserk {
        timer.berserk = now
            + if cast(ctx, &boss, 26662) {
                dialogue::say_by_guid(ctx, boss.guid, 2384);
                300000
            } else {
                100
            };
    }
    if get_encounter_state(ctx, timer.instance, ID) == ENCOUNTER_IN_PROGRESS {
        timer.arm(ctx);
    } else {
        timer.remove_buffet(ctx);
    }
}

pub(crate) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    // The template already applies Chill (28534) at spawn.
    let _ = mobility::set_react_state(ctx, unit.guid, eventai::CreatureReactState::Passive);
    let table = ctx.db.game_sapphiron_blizzard();
    table.guid().delete(unit.guid);
    table.insert(SapphironBlizzard {
        scheduled_id: 0,
        scheduled_at: schedule(ctx, time::now_ms(ctx) + 10),
        guid: unit.guid,
        instance: unit.instance_id,
        previous: Vec::new(),
    });
}

fn far_enough(distance_sq: f32) -> bool {
    distance_sq >= 15.0 * 15.0
}

impl SapphironBlizzard {
    fn steer(mut self, ctx: &ReducerContext, mut storm: WorldEntity, arrived: bool) {
        let target = ctx
            .db
            .game_sapphiron()
            .instance()
            .find(self.instance)
            .and_then(|fight| {
                player(ctx, fight.boss, 1, &self.previous, |u| {
                    far_enough(world::distance_sq(ctx, &storm, u))
                })
            });
        if let Some(target) = target {
            self.previous.push(target.guid);
            move_to(ctx, self.guid, world::position(ctx, &target).point());
        } else {
            // Cancel a point move when its timed recheck runs out of candidates.
            if storm.leg_ends_ms != 0 {
                leg::stop(ctx, &mut storm);
                storm.leg_ends_ms = 0;
                storm.update(ctx);
            }
            eventai::movement::apply(
                ctx,
                self.guid,
                eventai::current_definition_revision(ctx, self.guid),
                MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
                    RandomMovementIntent { radius_yd: 60 },
                )),
            );
        }
        let delay = if arrived { 8000 } else { seconds(ctx, 8, 10) };
        self.scheduled_id = 0;
        self.scheduled_at = schedule(ctx, time::now_ms(ctx) + delay);
        ctx.db.game_sapphiron_blizzard().insert(self);
    }
}

#[reducer]
pub fn advance_sapphiron_blizzard(ctx: &ReducerContext, timer: SapphironBlizzard) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_sapphiron_blizzard()
            .scheduled_id()
            .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MAP)
    {
        return;
    }
    if let Some(storm) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.guid)
        .filter(|u| {
            !u.dead && u.entry == BLIZZARD && u.map_id == MAP && u.instance_id == timer.instance
        })
    {
        timer.steer(ctx, storm, false);
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if point != 1 || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    match unit.entry {
        ENTRY => {
            let table = ctx.db.game_sapphiron();
            if let Some(mut timer) = table
                .instance()
                .find(unit.instance_id)
                .filter(|t| t.boss == unit.guid && t.phase == SapphironPhase::Moving)
            {
                table.scheduled_id().delete(timer.scheduled_id);
                timer.phase = SapphironPhase::LiftOff;
                timer.due = time::now_ms(ctx) + 250;
                timer.arm(ctx);
            }
        }
        BLIZZARD => {
            let table = ctx.db.game_sapphiron_blizzard();
            if let Some(timer) = table
                .guid()
                .find(unit.guid)
                .filter(|t| t.instance == unit.instance_id)
            {
                table.scheduled_id().delete(timer.scheduled_id);
                if let Some(storm) = ctx.db.game_world_entity().guid().find(unit.guid) {
                    timer.steer(ctx, storm, true);
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn forget_blizzard(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_sapphiron_blizzard().guid().delete(guid);
}

#[cfg(test)]
mod tests {
    use super::*;
    use SapphironPhase::*;

    #[test]
    fn sapphiron_counts_empty_bolt_attempts_and_waits_for_breath_before_landing() {
        assert!(!can_lift(10, 100));
        assert!(can_lift(11, 100));
        assert!(can_lift(u32::MAX / 10 + 1, u32::MAX));
        let mut timer = Sapphiron::pull(1, 2, 0);
        assert_eq!((timer.due, timer.blizzard), (40000, 10000));
        timer.phase = Bolts;
        timer.due = 6000;
        for due in [9500, 13000, 16500, 20000] {
            timer.after_bolt(timer.due);
            assert_eq!((timer.phase, timer.next()), (Bolts, due));
        }
        timer.after_bolt(timer.due);
        assert_eq!((timer.phase, timer.next()), (BreathVisual, 21500));
        for (success, phase, due) in [
            (false, BreathVisual, 21600),
            (true, Breath, 22100),
            (false, Breath, 22200),
            (true, Land, 29200),
            (false, Land, 29300),
            (true, Landing, 33300),
        ] {
            timer.breath_step(timer.due, success);
            assert_eq!((timer.phase, timer.next()), (phase, due));
        }
        timer.landed(timer.due, 50000);
        assert_eq!(
            (timer.phase, timer.next(), timer.due),
            (Ground, 34300, 83300)
        );
        assert_eq!(
            (timer.drain, timer.cleave, timer.tail, timer.berserk),
            (36300, 38300, 45300, 900000)
        );
    }

    #[test]
    fn sapphiron_blizzard_skips_top_threat_and_remembers_its_own_targets() {
        let ranked = || vec![(7, 300), (8, 200), (9, 100)];
        assert_eq!(candidates(ranked(), 1, &[8]).collect::<Vec<_>>(), [9]);
        assert_eq!(candidates(ranked(), 1, &[7]).collect::<Vec<_>>(), [8, 9]);
        assert_eq!(candidates(ranked(), 1, &[8, 9]).next(), None);
        assert!(!far_enough(224.99));
        assert!(far_enough(225.0));
        // Icebolt includes the tank and excludes only earlier choices this flight.
        assert_eq!(candidates(ranked(), 0, &[9, 8]).collect::<Vec<_>>(), [7]);
    }
}
