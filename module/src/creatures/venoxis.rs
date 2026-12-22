//! vmangos d9173eca boss_venoxis.cpp, Reset and UpdateAI.
use super::{
    ahnqiraj::cast,
    eventai::mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
    place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    combat,
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity,
    spell::{
        self,
        CreatureSpellStartMode::{Direct, Triggered},
    },
    threat, time, world, WorldEntity,
};
use spacetimedb::{
    log,
    rand::{seq::SliceRandom, Rng},
    table, ReducerContext, Table,
};

const MAP: u32 = 309;
const BOSS: u32 = 14507;
const SERPENT: u32 = 14884;
const FORM: u32 = 23849;
const CLOUD: u32 = 23861;
const SPIT: u32 = 23862;
const PARASITIC: u32 = 23865;
const FRENZY: u32 = 8269;

#[table(
    accessor = game_venoxis,
    name = "volatile_game_venoxis",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Venoxis {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub scale: f32,
    pub snake: bool,
    pub frenzy: bool,
    pub timers: Vec<u64>,
}
crate::outside_table_catalog!(game_venoxis);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Caster,
    Victim,
    Random,
}

// In UpdateAI order, with initial delay and inclusive repeat bounds in milliseconds.
type Attack = (u32, Target, u64, u64, u64);
const PRIEST: &[Attack] = &[
    (23858, Target::Caster, 7500, 14000, 16000),
    (23859, Target::Caster, 35000, 16000, 18000),
    (23860, Target::Victim, 10000, 8000, 12000),
    (23895, Target::Caster, 30500, 20000, 22000),
    (23979, Target::Victim, 30000, 15000, 25000),
];
const SNAKE: &[Attack] = &[
    (CLOUD, Target::Victim, 2000, 7000, 10000),
    (3391, Target::Victim, 5000, 10000, 20000),
    (SPIT, Target::Random, 5500, 15000, 20000),
    (PARASITIC, Target::Random, 10000, 10000, 10000),
];

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

impl Venoxis {
    fn new(unit: &WorldEntity, now: u64) -> Self {
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: now,
            scale: unit.scale_x,
            snake: false,
            frenzy: false,
            timers: PRIEST.iter().map(|a| a.2).collect(),
        }
    }

    fn transform(&mut self, hp: u32, max: u32) -> Option<threat::ScaleAllThreat> {
        if self.snake || u64::from(hp) * 2 >= u64::from(max) {
            return None;
        }
        self.snake = true;
        self.timers = SNAKE.iter().map(|a| a.2).collect();
        // DoResetThreat keeps zero-threat attackers on the list for both random draws.
        Some(threat::ScaleAllThreat {
            creature_guid: self.creature_guid,
            percent: -100,
        })
    }

    fn attacks(
        &mut self,
        diff: u64,
        mut attempt: impl FnMut(u32, Target) -> Option<bool>,
        mut roll: impl FnMut(u64, u64) -> u64,
    ) {
        let attacks = if self.snake { SNAKE } else { PRIEST };
        for (timer, &(id, target, _, low, high)) in self.timers.iter_mut().zip(attacks) {
            if *timer >= diff {
                *timer -= diff;
                continue;
            }
            // Priest casts always spend their turn. Snake casts retry on refusal.
            match attempt(id, target) {
                None if id == PARASITIC => *timer = 1000,
                Some(true) if id == PARASITIC => *timer = 10000,
                Some(true) => *timer = roll(low, high),
                _ if !self.snake => *timer = roll(low, high),
                _ => {}
            }
        }
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && !unit.dead {
        let rows = ctx.db.game_venoxis();
        if rows.creature_guid().find(unit.guid).is_none() {
            rows.insert(Venoxis::new(unit, time::now_ms(ctx)));
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_venoxis().creature_guid().delete(guid);
}

fn set_scale(ctx: &ReducerContext, guid: u64, scale: f32) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        unit.scale_x = scale;
        unit.update(ctx);
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    let Some(row) = ctx.db.game_venoxis().creature_guid().find(unit.guid) else {
        return;
    };
    forget(ctx, unit.guid);
    if row.snake {
        spell::strip_spell_auras(ctx, unit.guid, &[FORM, FRENZY]);
        set_scale(ctx, unit.guid, row.scale);
        let origins = ctx.db.game_creature_ai_summon_origin();
        let adds: Vec<_> = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(SERPENT)
            .filter(|u| u.map_id == MAP && u.instance_id == unit.instance_id)
            .filter(|u| {
                origins
                    .creature_guid()
                    .find(u.guid)
                    .is_some_and(|o| o.summoner_guid == unit.guid)
            })
            .map(|u| u.guid)
            .collect();
        for guid in adds {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != BOSS {
        return;
    }
    let guid = death.creature_guid;
    let row = ctx.db.game_venoxis().creature_guid().find(guid);
    forget(ctx, guid);
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(boss) {
        dialogue::say_by_guid(ctx, guid, 10460);
        cast(ctx, &unit, CLOUD, guid, Triggered);
        if let Some(row) = row {
            set_scale(ctx, guid, row.scale);
        }
    }
}

fn location(at: world::Position) -> SummonLocation {
    SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms: 25000,
        despawn: SummonDespawn::TimedOrDead,
    }
}

fn direct(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) -> bool {
    spell::start_creature_spell(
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

fn attempt(
    id: u32,
    target: Option<u64>,
    cast: impl FnOnce(u64) -> bool,
    summon: impl FnOnce(u64),
) -> Option<bool> {
    let target = target?;
    let started = cast(target);
    if started && id == PARASITIC {
        summon(target);
    }
    Some(started)
}

fn fight(ctx: &ReducerContext, row: &mut Venoxis, unit: &WorldEntity, victim: u64, diff: u64) {
    let guid = unit.guid;
    if let Some(reset) = row.transform(unit.health, unit.max_health) {
        dialogue::say_by_guid(ctx, guid, 10026);
        cast(ctx, unit, FORM, guid, Triggered);
        set_scale(ctx, guid, row.scale * 2.0);
        threat::scale_all_threat(ctx, reset);
    }
    row.attacks(
        diff,
        |id, target| {
            let target = match target {
                Target::Caster => Some(guid),
                Target::Victim => Some(victim),
                Target::Random => threat::ranked(ctx, guid)
                    .choose(&mut ctx.rng())
                    .map(|p| p.0),
            };
            attempt(
                id,
                target,
                |target| direct(ctx, unit, id, target),
                |target| {
                    let at = location(world::position(ctx, unit));
                    match place_temporary_summon(ctx, unit, SERPENT, at) {
                        Ok(add) => {
                            combat::arm_creature_engagement(ctx, add, target, true);
                        }
                        Err(e) => log::warn!("Venoxis {guid} could not summon serpent: {e}"),
                    }
                },
            )
        },
        |low, high| ctx.rng().gen_range(low..=high),
    );
    if !row.frenzy
        && u64::from(unit.health) * 5 < u64::from(unit.max_health)
        && !spell::has_aura(ctx, guid, FRENZY)
    {
        row.frenzy = direct(ctx, unit, FRENZY, guid);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_venoxis();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == row.instance_id);
        let previous = row.last_ms;
        row.last_ms = now;
        if let Some(victim) = victim.filter(|_| !spell::is_non_melee_spell_casting(ctx, guid)) {
            if !(27.0..=43.0).contains(&world::position(ctx, &unit).z) {
                combat::swing::evade(ctx, guid);
                continue;
            }
            fight(
                ctx,
                &mut row,
                &unit,
                victim.guid,
                now.saturating_sub(previous),
            );
        }
        if rows
            .creature_guid()
            .find(guid)
            .is_some_and(|r| r.last_ms == previous)
        {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn priest() -> Venoxis {
        Venoxis::new(&WorldEntity::blank(77, MAP, 9, [0.; 4]), 0)
    }

    #[test]
    fn crossing_half_resets_every_attackers_threat_once_and_starts_fresh_timers() {
        let mut row = priest();
        assert!(row.transform(50, 100).is_none());
        row.attacks(10001, |_, _| Some(false), |low, _| low);
        assert_eq!(row.timers, [14000, 24999, 8000, 20499, 19999]);
        let reset = row.transform(50, 101).unwrap();
        assert_eq!(reset.creature_guid, 77);
        for threat in [0, 1, 9000] {
            assert_eq!(threat::threat_after_percent_scale(threat, reset.percent), 0);
        }
        assert_eq!(row.timers, [2000, 5000, 5500, 10000]);
        assert!(row.transform(90, 100).is_none());
        assert!(row.transform(10, 100).is_none());
    }

    #[test]
    fn snake_attacks_have_strict_independent_timers_and_retry_refused_casts() {
        let mut row = priest();
        row.transform(49, 100).unwrap();
        row.attacks(2000, |_, _| panic!(), |_, _| panic!());
        let mut casts = Vec::new();
        row.attacks(
            8001,
            |id, target| {
                casts.push((id, target));
                match id {
                    SPIT => Some(false),
                    PARASITIC => None,
                    _ => Some(true),
                }
            },
            |_, high| high,
        );
        assert_eq!(
            casts,
            [
                (23861, Target::Victim),
                (3391, Target::Victim),
                (23862, Target::Random),
                (23865, Target::Random)
            ]
        );
        assert_eq!(row.timers, [10000, 20000, 3500, 1000]);
        row.attacks(3501, |_, _| Some(true), |low, _| low);
        assert_eq!(row.timers, [6499, 16499, 15000, 10000]);
    }

    #[test]
    fn only_a_successful_parasitic_cast_summons_at_the_boss_to_attack_its_target() {
        assert_eq!(attempt(PARASITIC, None, |_| panic!(), |_| panic!()), None);
        assert_eq!(
            attempt(PARASITIC, Some(7), |_| false, |_| panic!()),
            Some(false)
        );
        assert_eq!(attempt(SPIT, Some(7), |_| true, |_| panic!()), Some(true));
        let mut attacked = None;
        assert_eq!(
            attempt(
                PARASITIC,
                Some(7),
                |target| target == 7,
                |target| attacked = Some(target)
            ),
            Some(true)
        );
        assert_eq!(attacked, Some(7));
        let boss = WorldEntity::blank(77, MAP, 9, [1., 2., 39., 0.5]);
        let at = location(world::Position::stored(&boss));
        assert_eq!([at.x, at.y, at.z, at.orientation], [1., 2., 39., 0.5]);
        assert_eq!(at.lifetime_ms, 25000);
        assert_eq!(at.despawn, SummonDespawn::TimedOrDead);
    }
}
