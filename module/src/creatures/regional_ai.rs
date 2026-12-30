//! ScriptedAI callbacks from vmangos d9173eca. The combat clocks advance only
//! while the creature has a victim, except for Malgen's trap and Grenka's waves.
use super::{
    ahnqiraj::direct,
    cycle,
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
    },
    guardian, place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    aoi,
    combat::{self, reach::bounding_radius},
    game_melee_attack, game_world_entity, helpers, spell, threat, time, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, PACIFIED, SPAWNING};
use spacetimedb::{
    rand::{seq::SliceRandom, Rng},
    table, ReducerContext, Table,
};

const FELSTROM: u32 = 771;
const GRENKA: u32 = 4490;
const HARPY: u32 = 4100;
pub(crate) const JAINA: u32 = 4968;
const DOCTOR: u32 = 11831;
const TOAD: u32 = 15010;
const MALGEN: u32 = 16052;
const GNASHJAW: u32 = 16095;
const HIDDEN: u32 = SPAWNING | PACIFIED | IMMUNE_TO_NPC;

#[table(
    accessor = game_regional_ai,
    name = "volatile_game_regional_ai",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct RegionalAi {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub entry: u32,
    pub last_ms: u64,
    pub timers: Vec<u64>,
    pub wave: u8,
    pub player_guid: u64,
    pub pet_guid: u64,
}
crate::outside_table_catalog!(game_regional_ai);

fn timers(entry: u32) -> Option<Vec<u64>> {
    Some(match entry {
        FELSTROM => vec![1500],
        GRENKA => vec![5000],
        JAINA => vec![3000, 15000],
        DOCTOR => vec![5000, 15000, 15000, 4000],
        MALGEN => vec![8000, 15000, 10000, 0],
        _ => return None,
    })
}

fn due(timer: &mut u64, diff: u64) -> bool {
    if *timer < diff {
        true
    } else {
        *timer -= diff;
        false
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_regional_ai().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !matches!(unit.entry, FELSTROM | GRENKA | JAINA | DOCTOR | MALGEN) || hidden(unit) {
        return;
    }
    if unit.entry == MALGEN && !unit.dead {
        if let Some(row) = ctx.db.game_regional_ai().creature_guid().find(unit.guid) {
            if row.pet_guid != 0 && summoned_by(ctx, row.pet_guid) == Some(unit.guid) {
                let _ = mobility::force_despawn(ctx, row.pet_guid, 0);
            }
        }
    }
    forget(ctx, unit.guid);
}

fn summoned_by(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .map(|r| r.summoner_guid)
}

pub(crate) fn no_loot(ctx: &ReducerContext, unit: &WorldEntity, killer: Option<u64>) -> bool {
    let entry = |guid| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .map(|u| u.entry)
    };
    match unit.entry {
        FELSTROM => killer.and_then(entry) == Some(FELSTROM),
        HARPY => summoned_by(ctx, unit.guid).and_then(entry) == Some(GRENKA),
        _ => false,
    }
}

fn location(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    lifetime_ms: u32,
    despawn: SummonDespawn,
) -> SummonLocation {
    let at = world::position(ctx, unit);
    SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms,
        despawn,
    }
}

pub(crate) fn holds_attacks(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    hidden(unit) || (unit.entry == MALGEN && spell::has_aura(ctx, unit.guid, 5384))
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if hidden(unit) {
        return;
    }
    start(ctx, unit);
}

fn start(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(timers) = timers(unit.entry) else {
        return;
    };
    let rows = ctx.db.game_regional_ai();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    if unit.entry == JAINA {
        crate::native::chat::script_sound(
            ctx,
            unit.guid,
            5882,
            eventai::SoundPlayback::Distance(None),
        );
    }
    let mut pet_guid = 0;
    if unit.entry == MALGEN {
        let mut at = location(ctx, unit, 10000, SummonDespawn::TimedOutOfCombat);
        at.orientation = 0.;
        pet_guid = place_temporary_summon(ctx, unit, GNASHJAW, at).unwrap_or_default();
    }
    rows.insert(RegionalAi {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        entry: unit.entry,
        last_ms: time::now_ms(ctx),
        timers,
        wave: if unit.entry == GRENKA && !hidden(unit) {
            3
        } else {
            0
        },
        player_guid: 0,
        pet_guid,
    });
}

// EffectSummonWild precedes EffectInstaKill. Only the old body loses its loot.
pub(crate) fn resurrection(ctx: &ReducerContext, guid: u64, effect: u8) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead && u.entry == FELSTROM)
    else {
        return;
    };
    match effect {
        0 => {
            let _ = place_temporary_summon(
                ctx,
                &unit,
                FELSTROM,
                location(ctx, &unit, 0, SummonDespawn::WithCorpse),
            );
        }
        1 => {
            crate::native::spell::instant_kill(ctx, guid, guid, 3488);
            combat::force_creature_death(ctx, guid);
        }
        _ => {}
    }
}

fn harpy(second: bool) -> SummonLocation {
    let (x, y, z, orientation) = if second {
        (-5589.63, -1575.89, 11.75, 6.02)
    } else {
        (-5587.69, -1571.45, 11.21, 6.14)
    };
    SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 60000,
        despawn: SummonDespawn::TimedOrDead,
    }
}

// Conceal Grenka before insertion so viewers cannot observe a spawn followed by a vanish.
pub(super) fn prepare_summon(unit: &mut WorldEntity) {
    if unit.entry == GRENKA {
        unit.unit_flags |= HIDDEN;
    }
}

pub(super) fn spawned(ctx: &ReducerContext, unit: &WorldEntity) {
    if hidden(unit) {
        start(ctx, unit);
    }
}

pub(crate) fn hidden(unit: &WorldEntity) -> bool {
    unit.entry == GRENKA && unit.unit_flags & HIDDEN == HIDDEN
}

pub(crate) fn endurance(
    ctx: &ReducerContext,
    go: &crate::GameObject,
    player: u64,
) -> Result<(), String> {
    if ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(GRENKA)
        .any(|u| {
            let at = world::position(ctx, &u);
            !u.dead
                && helpers::in_same_partition(&u, go.map_id, go.instance_id)
                && (at.x - go.x).hypot(at.y - go.y).hypot(at.z - go.z) <= 100.
        })
    {
        return Ok(());
    }
    let guid = mobility::place_object_summon(ctx, go, GRENKA, harpy(true))?;
    let rows = ctx.db.game_regional_ai();
    if let Some(mut row) = rows.creature_guid().find(guid) {
        row.player_guid = player;
        rows.creature_guid().update(row);
    }
    Ok(())
}

fn wave(index: u8) -> &'static [bool] {
    match index {
        0 | 2 => &[false],
        1 => &[false, true],
        _ => &[],
    }
}

fn advance_wave(ctx: &ReducerContext, row: &mut RegionalAi, mut unit: WorldEntity, diff: u64) {
    if !due(&mut row.timers[0], diff) {
        return;
    }
    let (map, instance) = (unit.map_id, unit.instance_id);
    let attack = |guid| {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.player_guid)
            .is_some_and(|p| {
                p.is_player() && !p.dead && helpers::in_same_partition(&p, map, instance)
            })
        {
            combat::arm_creature_engagement(ctx, guid, row.player_guid, true);
        }
    };
    for &second in wave(row.wave) {
        if let Ok(guid) = place_temporary_summon(ctx, &unit, HARPY, harpy(second)) {
            attack(guid);
        }
    }
    row.wave += 1;
    row.timers[0] = 15000;
    if row.wave == 3 {
        unit.unit_flags &= !HIDDEN;
        let guid = unit.guid;
        unit.update(ctx);
        aoi::refresh_entity(ctx, guid);
        attack(guid);
    }
}

fn distance(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> f32 {
    world::distance_sq(ctx, a, b).sqrt() - bounding_radius(ctx, a) - bounding_radius(ctx, b)
}

fn farthest(candidates: impl Iterator<Item = (u64, f32)>) -> Option<u64> {
    let mut best = 10.;
    let mut target = None;
    for (guid, range) in candidates {
        if range > best && range < 20. {
            best = range;
            target = Some(guid);
        }
    }
    target
}

fn doctor(ctx: &ReducerContext, unit: &WorldEntity, t: &mut [u64], diff: u64) {
    let hex = due(&mut t[0], diff);
    let swarm = due(&mut t[1], diff);
    let release = due(&mut t[2], diff);
    let shock = due(&mut t[3], diff);
    if !(hex || swarm || release || shock) {
        return;
    }
    let units = ctx.db.game_world_entity();
    let victim = || {
        farthest(
            threat::ranked(ctx, unit.guid)
                .into_iter()
                .filter_map(|(guid, _)| {
                    let u = units.guid().find(guid)?;
                    Some((guid, distance(ctx, unit, &u)))
                }),
        )
    };
    if let Some(target) = hex.then(victim).flatten() {
        direct(ctx, unit, 24053, target);
        t[0] = ctx.rng().gen_range(20000..=40000);
    }
    if let Some(target) = swarm.then(victim).flatten() {
        for _ in 0..4 {
            if let Ok(guid) = place_temporary_summon(
                ctx,
                unit,
                TOAD,
                location(ctx, unit, 25000, SummonDespawn::TimedOrDead),
            ) {
                combat::arm_creature_engagement(ctx, guid, target, true);
            }
        }
        t[1] = ctx.rng().gen_range(10..=40u64) * 1000;
    }
    if release {
        if let Some(toad) = nearest(ctx, unit, TOAD, 40.) {
            let _ = spell::cast_triggered(ctx, toad.guid, 24065, toad.level as u8, toad.guid);
            let _ = mobility::force_despawn(ctx, toad.guid, 0);
        }
        t[2] = 1000;
    }
    if let Some(target) = shock.then(victim).flatten() {
        let _ = spell::cast_triggered(ctx, unit.guid, 17289, unit.level as u8, target);
        t[3] = ctx.rng().gen_range(5000..=20000);
    }
}

pub(super) fn nearest(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    entry: u32,
    radius: f32,
) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|u| !u.dead && helpers::in_same_partition(u, unit.map_id, unit.instance_id))
        .map(|u| (distance(ctx, unit, &u), u))
        .filter(|(d, _)| *d <= radius)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)))
        .map(|(_, u)| u)
}

fn attack_spell(roll: u8) -> (u32, u64, u64) {
    match roll {
        0 | 1 => (20678, 3, 10),
        2 | 3 => (20679, 3, 10),
        _ => (20680, 1, 3),
    }
}

fn jaina(ctx: &ReducerContext, unit: &WorldEntity, victim: u64, t: &mut [u64], diff: u64) {
    let guid = unit.guid;
    if spell::is_non_melee_spell_casting(ctx, guid) {
        return;
    }
    let at = world::position(ctx, unit);
    if due(&mut t[1], diff) {
        if ctx.rng().gen_range(0..5) == 0 && !guardian::has_guardian(ctx, guid, 10955) {
            if direct(ctx, unit, 20681, guid) {
                t[1] = ctx.rng().gen_range(10..=20u64) * 1000;
            }
        } else if direct(ctx, unit, 20682, victim) {
            t[1] = ctx.rng().gen_range(10..=30u64) * 1000;
            if (at.x + 4018.1).hypot(at.y + 4525.24) > 40. {
                threat::scale_selected_threat(
                    ctx,
                    threat::ScaleSelectedThreat {
                        creature_guid: guid,
                        source_guid: victim,
                        percent: -101,
                    },
                );
                combat::stop_attack_for(ctx, guid);
                combat::engage::clear_target(ctx, guid);
                if let Some(next) = threat::top_threat_target(ctx, guid) {
                    cycle::direct_attack(ctx, guid, next);
                }
            }
        }
    }
    if due(&mut t[0], diff) {
        let (id, min, max) = attack_spell(ctx.rng().gen_range(0..5));
        let target = if id == 20680 {
            let mut targets: Vec<_> =
                helpers::entities_near(ctx, unit.map_id, unit.instance_id, at.x, at.y, 25.)
                    .into_iter()
                    .filter(|u| {
                        !u.dead
                            && distance(ctx, unit, u) <= 25.
                            && combat::engage::may_harm(ctx, unit, u)
                    })
                    .map(|u| u.guid)
                    .collect();
            targets.sort_unstable();
            targets.choose(&mut ctx.rng()).copied()
        } else {
            Some(victim)
        };
        if target.is_some_and(|target| direct(ctx, unit, id, target)) {
            t[0] = ctx.rng().gen_range(min..=max) * 1000;
        }
    }
}

fn malgen(ctx: &ReducerContext, unit: &WorldEntity, t: &mut [u64], diff: u64) {
    let guid = unit.guid;
    if due(&mut t[2], diff)
        && spell::cast_triggered(ctx, guid, 5384, unit.level as u8, guid).is_ok()
    {
        if let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) {
            super::leg::stop(ctx, &mut actor);
            actor.update(ctx);
        }
        t[3] = 1000;
        t[2] = ctx.rng().gen_range(50000..=60000);
    }
    if t[3] != 0 {
        t[3] = t[3].saturating_sub(diff);
        if t[3] != 0 {
            return;
        }
        spell::strip_spell_auras(ctx, guid, &[5384]);
        let _ = spell::cast_triggered(ctx, guid, 13809, unit.level as u8, guid);
        if let Some(&(target, _)) = threat::ranked(ctx, guid).choose(&mut ctx.rng()) {
            cycle::direct_attack(ctx, guid, target);
        }
    }
    for (slot, id) in [(0, 20902), (1, 20735)] {
        if !due(&mut t[slot], diff) {
            continue;
        }
        // PlayerAtMinimumRangeAway searches world cells without a threat-list check.
        let at = world::position(ctx, unit);
        let target = helpers::entities_near(ctx, unit.map_id, unit.instance_id, at.x, at.y, 8.)
            .into_iter()
            .filter(|p| {
                if !p.is_player() || p.dead || crate::auth::is_game_master(ctx, p.guid) {
                    return false;
                }
                let pos = world::position(ctx, p);
                (pos.x - at.x).hypot(pos.y - at.y)
                    >= 8. + bounding_radius(ctx, unit) + bounding_radius(ctx, p)
            })
            .min_by_key(|p| p.guid);
        if target.is_some_and(|p| direct(ctx, unit, id, p.guid)) {
            t[slot] = if slot == 0 {
                ctx.rng().gen_range(18000..=24000)
            } else {
                20000
            };
        }
    }
}

fn suicide(timer: &mut u64, diff: u64, hp: u32, max: u32) -> bool {
    due(timer, diff) && u64::from(hp) * 10 <= u64::from(max)
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_regional_ai();
    let now = time::now_ms(ctx);
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(0u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.entry == row.entry && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let previous = row.last_ms;
        let diff = now.saturating_sub(previous);
        row.last_ms = now;
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .map(|a| a.target_guid);
        if unit.entry == GRENKA && row.wave < 3 {
            advance_wave(ctx, &mut row, unit, diff);
        } else {
            let t = &mut row.timers;
            match (unit.entry, victim) {
                (MALGEN, _) if victim.is_some() || t[3] != 0 => malgen(ctx, &unit, t, diff),
                (FELSTROM, Some(_)) if suicide(&mut t[0], diff, unit.health, unit.max_health) => {
                    forget(ctx, guid);
                    let _ = spell::cast_triggered(ctx, guid, 3488, unit.level as u8, guid);
                    continue;
                }
                (GRENKA, Some(_))
                    if u64::from(unit.health) * 100 < u64::from(unit.max_health) * 15 =>
                {
                    forget(ctx, guid);
                    eventai::flee_with_emote(ctx, guid);
                    continue;
                }
                (DOCTOR, Some(_)) => doctor(ctx, &unit, t, diff),
                (JAINA, Some(target)) => jaina(ctx, &unit, target, t, diff),
                _ => {}
            }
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

#[test]
fn felstrom_waits_past_initial_delay_and_checks_inclusive_ten_percent() {
    let mut timer = timers(FELSTROM).unwrap()[0];
    assert!(!suicide(&mut timer, 1500, 10, 100));
    assert!(!suicide(&mut timer, 1, 11, 100));
    assert!(suicide(&mut timer, 1, 10, 100));
}

#[test]
fn grenka_reveals_with_the_fourth_harpy_after_three_waves() {
    assert_eq!(timers(GRENKA).unwrap(), [5000]);
    assert_eq!(
        (0..4).map(|i| wave(i).len()).collect::<Vec<_>>(),
        [1, 2, 1, 0]
    );
    assert_eq!(wave(1), [false, true]);
    assert_eq!(harpy(true).lifetime_ms, 60000);
}

#[test]
fn jaina_rolls_two_fireballs_two_blasts_and_one_short_blizzard() {
    assert_eq!(timers(JAINA).unwrap(), [3000, 15000]);
    assert_eq!(
        [0, 1, 2, 3, 4].map(attack_spell),
        [
            (20678, 3, 10),
            (20678, 3, 10),
            (20679, 3, 10),
            (20679, 3, 10),
            (20680, 1, 3)
        ]
    );
}

#[test]
fn witch_doctor_uses_open_interval_and_first_farthest_threat() {
    assert_eq!(timers(DOCTOR).unwrap(), [5000, 15000, 15000, 4000]);
    assert_eq!(farthest([(1, 10.), (2, 20.)].into_iter()), None);
    assert_eq!(
        farthest([(1, 11.), (2, 19.), (3, 19.), (4, 24.)].into_iter()),
        Some(2)
    );
}

#[test]
fn malgen_aims_before_feigning_and_multishot_waits_fifteen_seconds() {
    let mut t = timers(MALGEN).unwrap();
    assert_eq!(t, [8000, 15000, 10000, 0]);
    assert!(due(&mut t[0], 8001));
    assert!(!due(&mut t[2], 8001));
    assert!(due(&mut t[2], 2000));
}
