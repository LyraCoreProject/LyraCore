//! Temple of Ahn'Qiraj, vmangos d9173eca boss_ouro.cpp (1.10+ timers).
use super::{
    ahnqiraj::cast,
    ai,
    cycle::{AggroTarget, EngageSink, IdleSink, Sensor},
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        MovementOperation,
    },
    leg, place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    combat::reach::{bounding_radius, in_melee_reach, MeleeBody},
    encounter::{self, ENCOUNTER_DONE, ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS},
    game_melee_attack, game_spell, game_spell_effect, game_world_entity,
    gameobject::script::{self, ObjectSummon},
    spell::{
        self,
        CreatureSpellStartMode::{Direct, Triggered},
    },
    threat, time, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
use spacetimedb::{log, table, ReducerContext, Table};

const MAP: u32 = 531;
const BOSS: u32 = 15517;
const TRIGGER: u32 = 15717;
pub(super) const MOUND: u32 = 15712;
pub(super) const SPAWNER: u32 = 15957;
pub(super) const SCARAB: u32 = 15718;
const SUBMERGED: u32 = NOT_SELECTABLE | 2; // UNIT_FLAG_SPAWNING
const SAND_BLAST: u32 = 26102;
const NATURE: u8 = 1 << 3;
const UNDERGROUND_MS: u64 = 30000;

#[derive(Debug, PartialEq, Eq)]
enum Dive {
    Animation,
    Hidden,
    Emerge,
}

fn dive_phase(now: u64, emerge: u64) -> Dive {
    if now > emerge {
        Dive::Emerge
    } else if emerge - now < UNDERGROUND_MS - 2000 {
        Dive::Hidden
    } else {
        Dive::Animation
    }
}

#[table(accessor = game_ouro, index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct Ouro {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_update: u64,
    pub sweep: u64,
    pub blast: u64,
    pub restore: u64,
    pub submerge: u64,
    pub grace: u64,
    pub no_melee: u64,
    /// Nonzero only after a successful Berserk.
    pub mound: u64,
    /// A zero deadline means Ouro is above ground.
    pub emerge: u64,
    pub trigger: u64,
    pub follow: u64,
    pub hidden: bool,
    pub summon_base: bool,
}
crate::outside_table_catalog!(game_ouro);

#[table(accessor = game_ouro_mound, index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct DirtMound {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub queued: u64,
    pub current: u64,
    pub change_at: u64,
    pub despawn_at: u64,
}
crate::outside_table_catalog!(game_ouro_mound);

impl DirtMound {
    fn new(creature_guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            queued: 0,
            current: 0,
            change_at: 0,
            despawn_at: now + UNDERGROUND_MS,
        }
    }

    fn queue(&mut self, player: u64) -> bool {
        if self.queued != 0 {
            return false;
        }
        self.queued = player;
        true
    }

    fn must_change(&self, now: u64, alive: bool, immune: bool) -> bool {
        self.current == 0 || !alive || immune || now > self.change_at
    }

    // GetUnit checks only presence for the queued player. Death and immunity
    // force another decision on the next update, even with time left.
    fn change(&mut self, now: u64, present: bool, roll: u64) {
        self.current = if present {
            std::mem::take(&mut self.queued)
        } else {
            0
        };
        self.change_at = now + roll % 10001;
    }
}

pub(super) fn queue_player(ctx: &ReducerContext, mound: u64, player: u64) {
    let rows = ctx.db.game_ouro_mound();
    if let Some(mut row) = rows.creature_guid().find(mound) {
        if row.queue(player) {
            rows.creature_guid().update(row);
        }
    }
}

pub(super) fn following(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    let row = ctx.db.game_ouro_mound().creature_guid().find(guid)?;
    (row.current != 0).then_some(row.current)
}

fn update_mounds(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let rows = ctx.db.game_ouro_mound();
    let due: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    let units = ctx.db.game_world_entity();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(mut mound) = units.guid().find(guid).filter(|u| {
            u.entry == MOUND && temple(u) && u.instance_id == row.instance_id && !u.dead
        }) else {
            rows.creature_guid().delete(guid);
            continue;
        };
        if now > row.despawn_at {
            cast(ctx, &mound, 26060, guid, Triggered);
            summon(ctx, &mound, 26060, SCARAB, 3);
            let _ = mobility::force_despawn(ctx, guid, 0);
            continue;
        }
        let player = |g: u64| {
            if g == 0 {
                return None;
            }
            units
                .guid()
                .find(g)
                .filter(|u| u.is_player() && u.map_id == MAP && u.instance_id == mound.instance_id)
        };
        // Without either GUID the random generator is already running.
        if row.current == 0 && row.queued == 0 {
            continue;
        }
        let alive = player(row.current).filter(|u| !u.dead);
        let immune = alive
            .as_ref()
            .is_some_and(|u| spell::immune_to_school(ctx, u, NATURE));
        if row.must_change(now, alive.is_some(), immune) {
            let present = player(row.queued).is_some();
            // An absent queued player stays queued. With no current target,
            // the timer cannot delay a retry, so there is no state to write.
            if row.current == 0 && !present {
                continue;
            }
            let previous = row.current;
            row.change(now, present, ctx.random());
            if previous != row.current {
                leg::stop(ctx, &mut mound);
                mound.leg_ends_ms = 0;
                mound.update(ctx);
            }
            rows.creature_guid().update(row);
        }
    }
}

fn temple(unit: &WorldEntity) -> bool {
    unit.map_id == MAP && unit.instance_id != 0
}

pub(crate) fn submerged(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && temple(unit) && unit.unit_flags & NOT_SELECTABLE != 0
}

pub(crate) fn hidden(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    submerged(unit)
        && ctx
            .db
            .game_ouro()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|r| r.hidden)
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_ouro().creature_guid().delete(guid);
    ctx.db.game_ouro_mound().creature_guid().delete(guid);
}

fn record(ctx: &ReducerContext, instance: u64, state: u8) {
    encounter::set_encounter_state(ctx, instance, BOSS, state).expect("Ouro encounter ID");
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if !temple(unit) || unit.dead {
        return false;
    }
    match unit.entry {
        SPAWNER => cast(ctx, unit, 26092, unit.guid, Direct),
        MOUND => {
            let rows = ctx.db.game_ouro_mound();
            rows.creature_guid().delete(unit.guid);
            rows.insert(DirtMound::new(
                unit.guid,
                unit.instance_id,
                time::now_ms(ctx),
            ));
            // The cycle gives follow priority over wandering around the summon point.
            eventai::movement::apply(
                ctx,
                unit.guid,
                eventai::current_definition_revision(ctx, unit.guid),
                MovementOperation::ReplaceIdle(
                    eventai::IdleMovementIntent::RandomAroundHomePosition(
                        eventai::RandomMovementIntent { radius_yd: 0 },
                    ),
                ),
            );
            flags(ctx, unit.guid, true);
            cast(ctx, unit, 26092, unit.guid, Direct);
            return true;
        }
        SCARAB => {
            let delay = if encounter::get_encounter_state(ctx, unit.instance_id, BOSS)
                == ENCOUNTER_IN_PROGRESS
            {
                45000
            } else {
                0
            };
            let _ = mobility::force_despawn(ctx, unit.guid, delay);
            return delay == 0;
        }
        _ => {}
    }
    false
}

fn in_sight(entry: u32, distance_sq: f32, radii: f32) -> bool {
    let range = if entry == SPAWNER {
        25.0 + radii
    } else {
        lyracore_shared::spatial::DEFAULT_VISIBILITY_RADIUS
    };
    distance_sq < range * range
}

fn attacks(roll: u32) -> bool {
    roll.is_multiple_of(6)
}

fn ruptures(dx: f32, dy: f32, radii: f32) -> bool {
    dx.hypot(dy) < 20.0 + radii
}

// The spawner, mounds and scarabs receive MoveInLineOfSight independently of normal aggro range.
pub(super) fn notice<W: EngageSink + IdleSink>(
    w: &W,
    s: &Sensor,
    targets: &[AggroTarget],
) -> Option<u64> {
    if (s.entry == SCARAB && s.victim.is_some()) || s.cannot_act {
        return None;
    }
    let radius = w.sensor_radius(s.guid);
    targets
        .iter()
        .find(|p| {
            p.is_player
                && p.map_id == s.map_id
                && p.instance_id == s.instance_id
                && in_sight(
                    s.entry,
                    super::cycle::dist_sq(p.at, s.at),
                    radius + p.bounding_radius,
                )
                && w.line_of_sight(s.guid, Some(s.at), p.at)
                && match s.entry {
                    SCARAB => attacks(w.roll()),
                    MOUND => true,
                    _ => w.can_spawn_ouro(p.guid),
                }
        })
        .map(|p| p.guid)
}

fn direct(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) -> bool {
    !spell::is_non_melee_spell_casting(ctx, unit.guid)
        && spell::start_creature_spell(
            ctx,
            spell::CreatureSpellStart {
                caster_guid: unit.guid,
                caster_level: unit.level as u8,
                spell_id: id,
                mode: Direct,
                target: spell::CreatureSpellTarget::Unit(target),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::Living,
            },
        )
        .is_ok()
}

// EffectSummonWild (41) is scripted for these spells. The first summon is at
// the destination and the rest scatter within the imported effect radius.
fn summon(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    id: u32,
    entry: u32,
    count: usize,
) -> Option<u64> {
    let duration = ctx.db.game_spell().spell_id().find(id)?.duration_ms;
    let radius = ctx
        .db
        .game_spell_effect()
        .id()
        .find(lyracore_package_delta::packed_spell_effect_id(id, 0))
        .map_or(0.0, |e| e.radius_yd);
    let at = world::position(ctx, unit);
    let mut first = None;
    for i in 0..count {
        let (x, y, z) = if i == 0 {
            (at.x, at.y, at.z)
        } else {
            let (x, y) = ai::wander_point(at.x, at.y, ctx.random(), ctx.random(), radius);
            (
                x,
                y,
                crate::terrain::snap_z(ctx, MAP, unit.instance_id, x, y, at.z),
            )
        };
        match place_temporary_summon(
            ctx,
            unit,
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation: at.orientation,
                lifetime_ms: duration,
                despawn: if duration == 0 {
                    SummonDespawn::WithCorpse
                } else {
                    SummonDespawn::TimedDeath
                },
            },
        ) {
            Ok(guid) => {
                first.get_or_insert(guid);
            }
            Err(e) => log::warn!("Ouro spell {id} failed to summon {entry}: {e}"),
        }
    }
    first
}

pub(super) fn spawn(ctx: &ReducerContext, guid: u64) {
    let units = ctx.db.game_world_entity();
    let Some(unit) = units
        .guid()
        .find(guid)
        .filter(|u| temple(u) && u.entry == SPAWNER && !u.dead)
    else {
        return;
    };
    if matches!(
        encounter::get_encounter_state(ctx, unit.instance_id, BOSS),
        ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE
    ) || !direct(ctx, &unit, 26061, guid)
    {
        return;
    }
    if let Some(boss) = summon(ctx, &unit, 26061, BOSS, 1).and_then(|g| units.guid().find(g)) {
        cast(ctx, &boss, 26262, boss.guid, Direct);
        eventai::start_zone_combat(ctx, boss.guid);
        let _ = mobility::force_despawn(ctx, guid, 0);
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != BOSS || !temple(unit) || unit.dead || submerged(unit) {
        return;
    }
    let rows = ctx.db.game_ouro();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    let now = time::now_ms(ctx);
    rows.insert(Ouro::ground(
        unit.guid,
        unit.instance_id,
        now,
        ctx.random(),
        true,
    ));
    record(ctx, unit.instance_id, ENCOUNTER_IN_PROGRESS);
    eventai::movement::apply(
        ctx,
        unit.guid,
        eventai::current_definition_revision(ctx, unit.guid),
        MovementOperation::SetImmobilized(eventai::ImmobilizationInstruction {
            enabled: true,
            combat_only: true,
        }),
    );
}

pub(super) fn hit(ctx: &ReducerContext, caster: u64, target: u64, spell: u32) {
    if spell == SAND_BLAST && ctx.db.game_ouro().creature_guid().find(caster).is_some() {
        threat::scale_selected_threat(
            ctx,
            threat::ScaleSelectedThreat {
                creature_guid: caster,
                source_guid: target,
                percent: -100,
            },
        );
    }
}

fn cleanup(ctx: &ReducerContext, unit: &WorldEntity, wipe: bool) {
    let guids: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((MAP, unit.instance_id))
        .filter(|u| {
            (u.entry == MOUND || (wipe && u.entry == SCARAB))
                && world::distance_sq(ctx, unit, u) <= 250.0 * 250.0
        })
        .map(|u| u.guid)
        .collect();
    for guid in guids {
        let _ = mobility::force_despawn(ctx, guid, 0);
    }
}

pub(crate) fn died(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == BOSS && temple(unit) {
        forget(ctx, unit.guid);
        record(ctx, unit.instance_id, ENCOUNTER_DONE);
        cast(ctx, unit, 26594, unit.guid, Triggered);
        script::remove_owned(ctx, unit.guid);
    }
}

pub(super) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == SCARAB && temple(unit) && !unit.dead {
        let _ = mobility::force_despawn(ctx, unit.guid, 45000);
        return;
    }
    if unit.entry != BOSS
        || !temple(unit)
        || unit.dead
        || ctx.db.game_ouro().creature_guid().find(unit.guid).is_none()
    {
        return;
    }
    forget(ctx, unit.guid);
    record(ctx, unit.instance_id, ENCOUNTER_FAILED);
    cleanup(ctx, unit, true);
    cast(ctx, unit, 26594, unit.guid, Triggered);
    script::remove_owned(ctx, unit.guid);
    cast(ctx, unit, 26063, unit.guid, Direct);
    flags(ctx, unit.guid, true);
    let _ = mobility::force_despawn(ctx, unit.guid, 2000);
    // The sole World Source spawner on map 531, resolved in this run.
    let _ = mobility::respawn(
        ctx,
        MAP,
        unit.instance_id,
        lyracore_shared::guid::creature(SPAWNER, 88073),
        false,
    );
}

fn flags(ctx: &ReducerContext, guid: u64, under: bool) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        if under {
            unit.unit_flags |= SUBMERGED;
            unit.target_guid = 0;
        } else {
            unit.unit_flags &= !SUBMERGED;
        }
        unit.update(ctx);
    }
}

fn face(ctx: &ReducerContext, guid: u64, target: &WorldEntity) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        let at = world::position(ctx, target);
        leg::stop_facing(ctx, &mut unit, (at.x, at.y));
        unit.target_guid = target.guid;
        unit.update(ctx);
    }
}

fn threats<'a>(
    ctx: &'a ReducerContext,
    unit: &'a WorldEntity,
) -> impl Iterator<Item = WorldEntity> + 'a {
    threat::ranked(ctx, unit.guid)
        .into_iter()
        .filter_map(move |(g, _)| ctx.db.game_world_entity().guid().find(g))
}

fn random_target(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    let targets = threat::ranked(ctx, unit.guid);
    (!targets.is_empty()).then(|| targets[ctx.random::<u32>() as usize % targets.len()].0)
}

fn base(ctx: &ReducerContext, unit: &WorldEntity) {
    cast(ctx, unit, 26133, unit.guid, Triggered);
    let object = ObjectSummon {
        entry: 180795,
        seconds: 0,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    if let Ok(go) = object.place_at(
        ctx,
        (MAP, unit.instance_id),
        world::position(ctx, unit),
        unit.guid,
        [0.; 4],
    ) {
        cast(ctx, unit, 26594, unit.guid, Triggered);
        let _ = script::animate(ctx, unit.guid, go.guid, 0);
    }
}

impl Ouro {
    fn ground(creature_guid: u64, instance_id: u64, now: u64, roll: u64, first: bool) -> Self {
        Self {
            creature_guid,
            instance_id,
            last_update: now,
            sweep: now + 20500,
            blast: now + 20000 + roll % 5001,
            restore: 0,
            submerge: now + 90000,
            grace: now + 10000,
            no_melee: now + if first { 3000 } else { 10000 },
            mound: 0,
            emerge: 0,
            trigger: 0,
            follow: 0,
            hidden: false,
            summon_base: true,
        }
    }

    fn should_dive(&mut self, now: u64, melee: bool) -> bool {
        if melee {
            self.no_melee = self.grace.max(now + 3000);
        } else if self.restore != 0 {
            self.no_melee += now.saturating_sub(self.last_update);
        }
        now > self.submerge || (!melee && now > self.no_melee)
    }

    fn dive(&mut self, ctx: &ReducerContext, unit: &WorldEntity, now: u64) {
        // A busy caster misses this periodic opportunity. No-melee retries independently.
        self.submerge = now + 90000;
        if !direct(ctx, unit, 26063, unit.guid) {
            return;
        }
        cast(ctx, unit, 26058, unit.guid, Triggered);
        summon(ctx, unit, 26058, MOUND, 5);
        cast(ctx, unit, 26284, unit.guid, Triggered);
        self.trigger = summon(ctx, unit, 26284, TRIGGER, 1).unwrap_or(0);
        self.follow = random_target(ctx, unit).unwrap_or(0);
        self.emerge = now + UNDERGROUND_MS;
        flags(ctx, unit.guid, true);
        threat::scale_all_threat(
            ctx,
            threat::ScaleAllThreat {
                creature_guid: unit.guid,
                percent: -100,
            },
        );
    }

    fn underground(
        &mut self,
        ctx: &ReducerContext,
        unit: &WorldEntity,
        victim: &WorldEntity,
        now: u64,
    ) {
        let units = ctx.db.game_world_entity();
        let trigger = units
            .guid()
            .find(self.trigger)
            .filter(|u| u.entry == TRIGGER && u.instance_id == unit.instance_id && u.map_id == MAP);
        let phase = dive_phase(now, self.emerge);
        if phase != Dive::Emerge {
            if phase == Dive::Hidden && !self.hidden {
                self.hidden = true;
                script::remove_owned(ctx, unit.guid);
            }
            if let (Some(mover), Some(target)) = (
                trigger,
                units
                    .guid()
                    .find(self.follow)
                    .filter(|u| u.instance_id == unit.instance_id && u.map_id == MAP && !u.dead),
            ) {
                let to = world::position(ctx, &target);
                let distance = world::position(ctx, &mover).dist_sq(&to).sqrt();
                if distance > 0.1 {
                    let speed = crate::modifiers::creature_run_speed(ctx, &mover);
                    let ms = (distance * 1000.0 / speed).ceil() as u32;
                    leg::start(
                        ctx,
                        mover,
                        leg::Course::straight((to.x, to.y, to.z), ms, true),
                    );
                }
            }
            return;
        }
        if !self.hidden {
            script::remove_owned(ctx, unit.guid);
        }
        self.hidden = false;
        flags(ctx, unit.guid, false);
        if let Some(trigger) = trigger {
            let at = world::position(ctx, &trigger);
            let Some(mut boss) = units.guid().find(unit.guid) else {
                return;
            };
            boss.place(at.x, at.y, at.z, world::MoveClock::Unchanged)
                .unexplored();
            boss.orientation = at.orientation;
            leg::park_facing(ctx, &boss, at.orientation);
            boss.update(ctx);
        }
        if !direct(ctx, unit, 26262, unit.guid) {
            flags(ctx, unit.guid, true);
            return;
        }
        spell::strip_spell_auras(ctx, unit.guid, &[26063]);
        let Some(boss) = units.guid().find(unit.guid) else {
            return;
        };
        face(ctx, boss.guid, victim);
        let radius = bounding_radius(ctx, &boss);
        let targets: Vec<_> = threats(ctx, &boss)
            .filter(|p| {
                let at = world::position(ctx, p);
                ruptures(
                    boss.x - at.x,
                    boss.y - at.y,
                    radius + bounding_radius(ctx, p),
                )
            })
            .map(|p| p.guid)
            .collect();
        for target in targets {
            cast(ctx, &boss, 26100, target, Triggered);
        }
        cleanup(ctx, &boss, false);
        eventai::movement::apply(
            ctx,
            boss.guid,
            eventai::current_definition_revision(ctx, boss.guid),
            MovementOperation::SetHome(eventai::HomePosition::Current),
        );
        *self = Self::ground(boss.guid, boss.instance_id, now, ctx.random(), false);
    }

    fn fight(&mut self, ctx: &ReducerContext, unit: &WorldEntity, victim: &WorldEntity, now: u64) {
        if self.emerge != 0 {
            self.underground(ctx, unit, victim, now);
            return;
        }
        if self.summon_base {
            base(ctx, unit);
            self.summon_base = false;
        }
        if now > self.sweep && direct(ctx, unit, 26103, unit.guid) {
            self.sweep = now + 20500;
        }
        if now > self.blast {
            if let Some(player) = threats(ctx, unit).find(|p| p.is_player()) {
                face(ctx, unit.guid, &player);
                if direct(ctx, unit, SAND_BLAST, player.guid) {
                    self.blast = now + 20000 + ctx.random::<u64>() % 5001;
                    self.restore = now + 2100;
                }
            }
        }
        if self.restore != 0 && now >= self.restore {
            face(ctx, unit.guid, victim);
            self.restore = 0;
        }
        let melee = in_melee_reach(&MeleeBody::of(ctx, unit), &MeleeBody::of(ctx, victim));
        if self.mound == 0 {
            if ai::hp_pct_below(unit.health, unit.max_health, 20)
                && direct(ctx, unit, 26615, unit.guid)
            {
                self.mound = now + 10000;
                return;
            }
            if self.should_dive(now, melee) {
                self.dive(ctx, unit, now);
            }
        } else {
            if now > self.mound && direct(ctx, unit, 26617, unit.guid) {
                summon(ctx, unit, 26617, MOUND, 1);
                self.mound = now + 10000;
            }
            if !melee && !spell::is_non_melee_spell_casting(ctx, unit.guid) {
                if let Some(target) = random_target(ctx, unit) {
                    direct(ctx, unit, 26616, target);
                }
            }
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    // Mounds hatch before an emergence on the same tick clears the arena.
    update_mounds(ctx, scope, now);
    let rows = ctx.db.game_ouro();
    let due: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in due {
        let guid = row.creature_guid;
        let units = ctx.db.game_world_entity();
        let Some(unit) = units.guid().find(guid).filter(|u| {
            u.entry == BOSS && temple(u) && u.instance_id == row.instance_id && !u.dead
        }) else {
            forget(ctx, guid);
            continue;
        };
        if !crate::combat::is_engaged(ctx, guid) {
            evade(ctx, &unit);
            continue;
        }
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|u| !u.dead && u.instance_id == unit.instance_id && u.map_id == MAP)
        else {
            continue;
        };
        let hidden = row.hidden;
        row.fight(ctx, &unit, &victim, now);
        if rows.creature_guid().find(guid).is_some() {
            let changed = hidden != row.hidden;
            row.last_update = now;
            rows.creature_guid().update(row);
            if changed {
                crate::aoi::refresh_entity(ctx, guid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mound_keeps_the_first_sighting_until_a_strict_timeout_or_forced_change() {
        let mut row = DirtMound::new(1, 2, 1000);
        assert!(row.queue(7));
        assert!(!row.queue(8));
        assert!(row.must_change(1000, false, false));
        row.change(1000, true, 10000);
        assert_eq!((row.current, row.queued), (7, 0));
        assert!(row.queue(8));
        assert!(!row.must_change(11000, true, false));
        assert!(row.must_change(11001, true, false));
        assert!(row.must_change(1001, false, false));
        assert!(row.must_change(1001, true, true));
        row.change(1001, true, 0);
        assert_eq!((row.current, row.queued), (8, 0));
        assert!(!row.must_change(1001, true, false));
        assert!(row.must_change(1002, true, false));
        assert_eq!(row.despawn_at, 31000);
    }

    #[test]
    fn mound_wanders_without_a_player_and_retries_an_unresolved_queue() {
        let mut row = DirtMound::new(1, 2, 0);
        row.queue(7);
        row.change(1, true, 0);
        row.change(2, false, 9000);
        assert_eq!((row.current, row.queued), (0, 0));
        assert!(row.queue(8));
        assert!(row.must_change(3, false, false));
        row.change(3, false, 9000);
        assert_eq!((row.current, row.queued), (0, 8));
        assert!(!row.queue(9));
        row.change(4, true, 5000);
        assert_eq!((row.current, row.queued), (8, 0));
    }

    #[test]
    fn sight_checks_include_model_edges_and_only_one_scarab_roll_in_six() {
        assert!(in_sight(SPAWNER, 26.4_f32.powi(2), 1.5));
        assert!(!in_sight(SPAWNER, 26.5_f32.powi(2), 1.5));
        assert!(in_sight(SCARAB, 30.0_f32.powi(2), 0.0));
        assert_eq!(
            (0..12).filter(|&roll| attacks(roll)).collect::<Vec<_>>(),
            [0, 6]
        );
    }

    #[test]
    fn first_pull_and_reemergence_have_different_melee_grace() {
        let mut pull = Ouro::ground(1, 2, 1000, 0, true);
        assert!(!pull.should_dive(4000, false));
        assert!(pull.should_dive(4001, false));
        let mut next = Ouro::ground(1, 2, 1000, 5000, false);
        assert!(!next.should_dive(11000, false));
        assert!(next.should_dive(11001, false));
        assert_eq!((pull.blast, next.blast, next.sweep), (21000, 26000, 21500));
    }

    #[test]
    fn tank_contact_refreshes_melee_grace_and_sand_blast_pauses_only_that_clock() {
        let mut row = Ouro::ground(1, 2, 0, 0, true);
        assert!(!row.should_dive(2000, true));
        assert_eq!(row.no_melee, 10000);
        assert!(!row.should_dive(20000, true));
        row.last_update = 20000;
        row.restore = 22100;
        assert!(!row.should_dive(22000, false));
        assert_eq!(row.no_melee, 25000);
        assert!(!row.should_dive(90000, true));
        assert!(row.should_dive(90001, true));
    }

    #[test]
    fn submerge_hides_after_two_seconds_and_emerges_after_thirty() {
        let end = 1000 + UNDERGROUND_MS;
        assert_eq!(dive_phase(3000, end), Dive::Animation);
        assert_eq!(dive_phase(3001, end), Dive::Hidden);
        assert_eq!(dive_phase(31000, end), Dive::Hidden);
        assert_eq!(dive_phase(31001, end), Dive::Emerge);
    }

    #[test]
    fn rupture_uses_strict_horizontal_distance_between_model_edges() {
        assert!(ruptures(12., 16., 0.1));
        assert!(!ruptures(12., 16., 0.));
        assert!(!ruptures(21., 0., 1.));
    }
}
