//! Spell summons and the encounter overrides for their placement.
mod shredder;

use std::f32::consts::FRAC_PI_4;

use lyracore_protocol::codec::ExecuteLog;
use spacetimedb::{log, ReducerContext};

use crate::creatures::{
    eventai::mobility::{place_wild_summon, SummonDespawn},
    place_temporary_summon, SummonLocation,
};
use crate::gameobject::script::ObjectSummon;
use crate::{game_creature_spawn, game_spell, game_world_entity, SpellEffect, WorldEntity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Summon {
    Pet(u32),
    Object(u32),
    Wild(u32, Option<i8>),
    Guardian(u32),
    Infernal,
    Demon(u32),
}

pub(super) fn from_template(effect: &SpellEffect) -> Option<Summon> {
    use lyracore_shared::spell::taxonomy::{P_ENTRY, P_GAMEOBJECT_ENTRY};
    let entry = u32::try_from(effect.p0).ok().filter(|&id| id != 0)?;
    match (effect.p1, effect.p0_kind) {
        (28, P_ENTRY) => Some(Summon::Pet(entry)),
        (41, P_ENTRY) => Some(Summon::Wild(entry, None)),
        (42, P_ENTRY) => Some(Summon::Guardian(entry)),
        (76, P_GAMEOBJECT_ENTRY) => Some(Summon::Object(entry)),
        (112, P_ENTRY) => Some(Summon::Demon(entry)),
        _ => None,
    }
}

#[test]
fn summoned_templates_distinguish_guards_wild_units_objects_and_demons() {
    use lyracore_shared::spell::taxonomy::{P_ENTRY, P_GAMEOBJECT_ENTRY};
    for (source, tag, expected) in [
        (28, P_ENTRY, Summon::Pet(42)),
        (41, P_ENTRY, Summon::Wild(42, None)),
        (42, P_ENTRY, Summon::Guardian(42)),
        (76, P_GAMEOBJECT_ENTRY, Summon::Object(42)),
        (112, P_ENTRY, Summon::Demon(42)),
    ] {
        let mut e = SpellEffect::blank(1, 0);
        e.p1 = source;
        e.p0_kind = tag;
        assert_eq!(from_template(&e), None);
        e.p0 = 42;
        assert_eq!(from_template(&e), Some(expected));
    }
}

// Build 5875 spell_template EffectMiscValue1 and EffectImplicitTargetA1.
// Directional targets use eighths of a turn relative to the caster's facing.
pub(super) fn child(spell: u32) -> Option<Summon> {
    use Summon::*;
    Some(match spell {
        25003 => Wild(16121, Some(0)),
        28240 => Wild(16363, None),
        28389 => Wild(16419, None),
        28186 => Wild(16336, None),
        27883 => Wild(16306, None),
        28187 => Wild(16338, None),
        9998 => Wild(7168, None),
        11088 => Guardian(7786),
        11894 => Guardian(8156),
        // Summon Voidwalkers triggers the other two spells itself. All three
        // summon a single guardian at radius zero.
        15092..=15094 => Guardian(8996),
        16447 => Object(175584),
        16710 => Wild(10776, Some(1)),
        17647 => Object(176510),
        18987 => Object(crate::gameobject::darrowshire::BUNDLE),
        20494 | 20495 => Object(177704),
        21544 => Wild(13378, Some(0)),
        21565 => Wild(13416, Some(0)),
        21968 => Guardian(13743),
        22392 => Wild(14101, None),
        23419 => Wild(14662, Some(1)),
        1122 | 23426 | 24670 => Infernal,
        24101..=24108 => Object(
            [
                180206, 180209, 180208, 180207, 180210, 180211, 180214, 180213,
            ][(spell - 24101) as usize],
        ),
        24904 => Object(180517),
        27690..=27693 => Wild(16119, Some([0, 4, -2, 2][(spell - 27690) as usize])),
        27696..=27699 => Wild(16120, Some([1, -1, -3, 3][(spell - 27696) as usize])),
        25681..=25683 => Guardian(15527),
        28535 => Object(181247),
        28561 => Wild(16474, Some(1)),
        _ => return None,
    })
}

fn object_seconds(spell: u32, duration_ms: u32) -> u32 {
    match spell {
        // Sapphiron's ice block must outlast Ice Bomb.
        28535 => 30,
        _ if duration_ms == u32::MAX => 0,
        _ => duration_ms / 1000,
    }
}

fn location(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    lifetime_ms: u32,
    despawn: SummonDespawn,
) -> SummonLocation {
    let at = crate::world::position(ctx, unit);
    SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms,
        despawn,
    }
}

type Point = (f32, f32, f32);

// None means a required destination does not exist. Some(None) uses the
// ordinary placement rule for an unpositioned summon.
pub(in crate::spell::cast) fn destination(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster: u64,
    target: u64,
    dest: Option<Point>,
) -> Option<Option<Point>> {
    use super::super::targeting;
    use crate::spell::tables::{game_spell_script_target, game_spell_target_position};
    let mode = targeting::area_mode(ctx, e);
    if dest.is_some() || mode == 0 {
        return Some(dest);
    }
    let units = ctx.db.game_world_entity();
    let unit = units.guid().find(caster)?;
    let point = match mode {
        17 => {
            let at = ctx
                .db
                .game_spell_target_position()
                .spell_id()
                .find(e.spell_id)?;
            if at.map_id != unit.map_id {
                return None;
            }
            (at.x, at.y, at.z)
        }
        18 => crate::world::position(ctx, &unit).point(),
        53 => crate::world::position(ctx, &units.guid().find(target)?).point(),
        46 => {
            let spell = ctx.db.game_spell().spell_id().find(e.spell_id)?;
            if let Some(go) = targeting::activation_target(ctx, &unit, &spell, e) {
                (go.x, go.y, go.z)
            } else {
                let rows: Vec<_> = ctx
                    .db
                    .game_spell_script_target()
                    .by_spell()
                    .filter(e.spell_id)
                    .collect();
                let at = crate::world::position(ctx, &unit);
                let range = spell.range_yd as f32;
                let nearest = crate::helpers::area_candidates(
                    ctx,
                    unit.map_id,
                    unit.instance_id,
                    at.x,
                    at.y,
                    range,
                )
                .into_iter()
                .filter(|u| targeting::script_match(&rows, e.effect_index, u))
                .map(|u| (crate::world::distance_sq(ctx, &unit, &u), u))
                .filter(|(distance, _)| *distance <= range * range)
                .min_by_key(|(distance, u)| (distance.to_bits(), u.guid))?
                .1;
                crate::world::position(ctx, &nearest).point()
            }
        }
        _ => {
            let turns = match mode {
                32 | 44 => 1,
                41 => -1,
                42 => -3,
                43 => 3,
                47 => 0,
                48 => 4,
                49 => 2,
                50 => -2,
                _ => return Some(None),
            };
            let mut at = location(ctx, &unit, 0, SummonDespawn::WithCorpse);
            // MovePositionToFirstCollision aims one collision height above
            // the destination. A known floor projects the endpoint back down.
            let height = crate::combat::reach::collision_height(ctx, &unit);
            offset(ctx, &unit, &mut at, turns, e.radius_yd, Some(height));
            (at.x, at.y, at.z)
        }
    };
    Some(Some(point))
}

fn directional_endpoint(
    start: Point,
    angle: f32,
    radius: f32,
    rise: f32,
    deck: Option<crate::transport::timetable::Pose>,
    route: impl FnOnce(Point) -> Option<Point>,
) -> Point {
    let (x, y, z) = start;
    if let Some(deck) = deck {
        // Decks have no world navigation cells. Use a direct path in passenger
        // coordinates, preserving deck height even above water or terrain.
        let [x, y, z, facing] = deck.relative([x, y, z, angle]);
        let (sin, cos) = facing.sin_cos();
        let [x, y, z, _] = deck.carry([x + radius * cos, y + radius * sin, z, facing]);
        return (x, y, z);
    }
    let (sin, cos) = angle.sin_cos();
    let goal = (x + radius * cos, y + radius * sin, z + rise);
    if radius == 0.0 {
        return goal;
    }
    route(goal).unwrap_or(start)
}

fn offset(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    at: &mut SummonLocation,
    turns: i8,
    radius: f32,
    collision_height: Option<f32>,
) {
    let angle = at.orientation + f32::from(turns) * FRAC_PI_4;
    let start = (at.x, at.y, at.z);
    let deck = crate::transport::passenger_frame(ctx, unit);
    let (x, y, z) = directional_endpoint(
        start,
        angle,
        radius,
        collision_height.unwrap_or_default(),
        deck,
        |destination| {
            crate::nav::route_path(ctx, unit.map_id, unit.instance_id, start, destination, 0.0)
                .points
                .last()
                .copied()
        },
    );
    let ground = |x, y, z| {
        if deck.is_some() {
            z
        } else if collision_height.is_none() {
            crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, z)
        } else {
            crate::terrain::walking_z(ctx, unit.map_id, unit.instance_id, x, y, start.2, z)
        }
    };
    let z = ground(x, y, z);
    let probe = collision_height.unwrap_or(1.0);
    let from = [at.x, at.y, at.z + probe];
    let to = [x, y, z + probe];
    if let Some(hit) = crate::vmap::collision_ray(ctx, unit.map_id, unit.instance_id, from, to) {
        let distance = (hit[0] - at.x).hypot(hit[1] - at.y);
        if distance <= 1.0 {
            return;
        }
        let scale = (distance - 1.0) / distance;
        at.x += (hit[0] - at.x) * scale;
        at.y += (hit[1] - at.y) * scale;
        at.z = ground(at.x, at.y, at.z + (hit[2] - from[2]) * scale);
    } else {
        (at.x, at.y, at.z) = (x, y, z);
    }
}

#[test]
fn directional_summons_take_partial_paths_and_preserve_deck_offsets() {
    let start = (100.0, 202.0, 32.0);
    let partial = directional_endpoint(start, 0.0, 10.0, 2.0, None, |dest| {
        assert_eq!(dest, (110.0, 202.0, 34.0));
        Some((104.0, 203.0, 33.0))
    });
    assert_eq!(partial, (104.0, 203.0, 33.0));
    assert_eq!(
        directional_endpoint(start, 0.0, 10.0, 2.0, None, |_| None),
        start
    );
    let deck = crate::transport::timetable::Pose {
        map_id: 0,
        position: [100.0, 200.0, 30.0],
        orientation: std::f32::consts::FRAC_PI_2,
    };
    let end = directional_endpoint(
        start,
        deck.orientation,
        5.0,
        2.0,
        Some(deck),
        |_| unreachable!(),
    );
    assert_eq!(end, (100.0, 207.0, 32.0));
}

fn eranikus_line(spell: u32, roll: impl FnOnce() -> u32) -> Option<u32> {
    (spell == 12766).then(|| 4438 + roll())
}

// A dummy script can spawn the same creature as an actual summon effect.
// Only the latter calls AddExecuteLogInfo.
fn summon_log(source: i32, guid: u64) -> Option<ExecuteLog> {
    matches!(source, 28 | 41 | 42 | 50 | 76 | 104..=107 | 112).then_some(ExecuteLog::Target {
        effect: source as u32,
        guid,
    })
}

#[test]
fn scripted_summons_log_the_created_guid_only_for_summon_effects() {
    for effect in [28, 41, 42, 50, 76, 104, 105, 106, 107, 112] {
        assert_eq!(
            summon_log(effect, 987),
            Some(ExecuteLog::Target {
                effect: effect as u32,
                guid: 987
            })
        );
    }
    for effect in [0, 3, 61, 73, 77] {
        assert_eq!(summon_log(effect, 987), None);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep summon placement overrides together by spell ID"
)]
pub(super) fn place(
    ctx: &ReducerContext,
    (caster, original): (u64, u64),
    cast_item: Option<u64>,
    effect: &SpellEffect,
    summon: Summon,
    dest: Option<(f32, f32, f32)>,
    execute: &mut Vec<ExecuteLog>,
) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(effect.spell_id) else {
        return;
    };
    let duration = spell.duration_ms;
    let mut record = |guid| {
        if let Some(entry) = summon_log(effect.p1, guid) {
            execute.push(entry);
        }
    };
    let result = match summon {
        Summon::Pet(entry) => {
            let at = crate::world::position(ctx, &unit);
            let (x, y, z) = dest.unwrap_or(at.point());
            if let Some(guid) = crate::creatures::pet::summon_if_empty(
                ctx,
                &unit,
                entry,
                effect.spell_id,
                [x, y, z, -at.orientation],
            ) {
                record(guid);
            }
            return;
        }
        Summon::Object(entry) => {
            let mut position = crate::world::position(ctx, &unit);
            if let Some((x, y, z)) =
                dest.filter(|_| effect.p1 == 76 || matches!(effect.spell_id, 16447 | 17647))
            {
                (position.x, position.y, position.z) = (x, y, z);
            }
            let object = ObjectSummon {
                entry,
                seconds: object_seconds(effect.spell_id, duration),
                x_bits: 0,
                y_bits: 0,
                z_bits: 0,
                orientation_bits: 0,
            };
            let mut point = position;
            if entry == 165578 {
                let Some((x, y, z)) = dest else { return };
                (point.x, point.y, point.z) = (x, y, z);
            }
            // EffectSummonObjectWild leaves the object unowned.
            object
                .place_by_spell(
                    ctx,
                    (unit.map_id, unit.instance_id),
                    point,
                    0,
                    effect.spell_id,
                )
                .map(|go| record(crate::gameobject::script::client_id(ctx, &go)))
        }
        Summon::Wild(entry, turns) => {
            let rule = if duration == 0 {
                SummonDespawn::WithCorpse
            } else {
                SummonDespawn::TimedDeath
            };
            let mut at = location(ctx, &unit, duration, rule);
            if let Some((x, y, z)) = dest.filter(|_| turns.is_none() && effect.p1 == 41) {
                (at.x, at.y, at.z) = (x, y, z);
            }
            if let Some(turns) = turns {
                offset(ctx, &unit, &mut at, turns, effect.radius_yd, None);
            }
            // Summon Blizzard launches at the selected unit with encounter credit
            // retained by the parent caster.
            let credited = if effect.spell_id == 28561 && original != caster {
                ctx.db.game_world_entity().guid().find(original)
            } else {
                None
            };
            use crate::game_creature_template;
            let creator_loot = ctx
                .db
                .game_creature_template()
                .entry()
                .find(entry)
                .is_some_and(|template| template.creator_loot);
            let summon = if let Some(spell) = shredder::possession(effect.spell_id)
                .or_else(|| creator_loot.then_some(effect.spell_id))
            {
                crate::creatures::eventai::mobility::place_scripted_summon(
                    ctx, &unit, entry, at, spell,
                )
            } else {
                place_wild_summon(
                    ctx,
                    credited.as_ref().unwrap_or(&unit),
                    entry,
                    at,
                    effect.spell_id,
                )
            };
            summon.map(|guid| {
                record(guid);
                if creator_loot {
                    crate::loot::tag::record_first_threat(ctx, guid, unit.guid);
                }
                if let Some(text) =
                    eranikus_line(effect.spell_id, || super::caster_roll(ctx, caster, 7))
                {
                    if let Some(speaker) = ctx.db.game_world_entity().guid().find(guid) {
                        crate::encounter::dungeons::dialogue::speak(
                            ctx,
                            speaker,
                            text,
                            caster,
                            Some(lyracore_shared::chat::broadcast_chat::CREATURE_WHISPER),
                        );
                    }
                }
            })
        }
        Summon::Guardian(entry) => {
            if !unit.is_player() {
                let count = ctx
                    .db
                    .game_world_entity()
                    .by_owner_guid()
                    .filter(caster)
                    .filter(|u| {
                        u.entry == entry
                            && !u.dead
                            && crate::creatures::guardian::is_guardian(ctx, u.guid)
                    })
                    .take(16)
                    .count();
                if count > 15 {
                    return;
                }
            }
            let mut at = location(ctx, &unit, duration, SummonDespawn::TimedOrCorpse);
            if let Some((x, y, z)) = dest {
                (at.x, at.y, at.z) = (x, y, z);
                at.orientation = -at.orientation;
            }
            if entry == 13743 {
                // EffectSummonGuardian checks the cap once for the whole cast.
                // The first guardian occupies the caster destination.
                let seed = ctx.random();
                let facing = crate::world::position(ctx, &unit).orientation;
                for index in 0..3 {
                    let mut spawn = at;
                    if index == 0 {
                        spawn.orientation = -facing;
                    } else {
                        use spacetimedb::rand::Rng;
                        spawn.orientation = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
                        offset(
                            ctx,
                            &unit,
                            &mut spawn,
                            0,
                            ctx.rng().gen_range(0.0..=effect.radius_yd),
                            None,
                        );
                        spawn.orientation = facing;
                    }
                    match crate::creatures::eventai::mobility::place_spell_guardian(
                        ctx,
                        &unit,
                        entry,
                        spawn,
                        seed,
                        effect.spell_id,
                        cast_item,
                    ) {
                        Ok(guid) => record(guid),
                        Err(err) => log::warn!("Celebras guardian: {err}"),
                    }
                }
                return;
            }
            if entry == 8996 && dest.is_none() {
                at.orientation = -at.orientation;
            }
            crate::creatures::eventai::mobility::place_spell_guardian(
                ctx,
                &unit,
                entry,
                at,
                ctx.random(),
                effect.spell_id,
                cast_item,
            )
            .map(|guid| {
                record(guid);
                // boss_doomrelAI::JustSummoned draws independently for each guardian.
                if unit.entry == crate::encounter::blackrock_depths::DOOMREL && entry == 8996 {
                    if let Some(target) = super::threat::random_attacker(ctx, caster, caster) {
                        crate::combat::arm_creature_engagement(ctx, guid, target, true);
                    }
                }
            })
        }
        Summon::Infernal | Summon::Demon(_) => {
            let lifetime = if matches!(duration, 0 | u32::MAX) {
                3_600_000
            } else {
                duration
            };
            let mut at = location(ctx, &unit, lifetime, SummonDespawn::TimedCombatOrDead);
            let inferno = matches!(effect.spell_id, 1122 | 24670);
            let entry = if let Summon::Demon(entry) = summon {
                if let Some((x, y, z)) = dest {
                    (at.x, at.y, at.z) = (x, y, z);
                }
                entry
            } else if inferno {
                let Some((x, y, z)) = dest else { return };
                (at.x, at.y, at.z) = (x, y, z);
                effect.p0 as u32
            } else {
                14668
            };
            place_wild_summon(ctx, &unit, entry, at, effect.spell_id).map(|guid| {
                record(guid);
                if let Some(mut demon) = ctx.db.game_world_entity().guid().find(guid) {
                    demon.level = unit.level;
                    demon.update(ctx);
                    if inferno {
                        crate::spell::warlock::inferno(ctx, caster, guid, unit.level as u8);
                    }
                }
            })
        }
    };
    if let Err(err) = result {
        log::info!("spell {} summon failed: {err}", effect.spell_id);
    }
}

// GameObject::SetRespawnTime treats a nonpositive difference as no timer.
fn prison_seconds(now: i64, respawn: Option<i64>) -> u32 {
    let Some(end) = respawn else { return 0 };
    let seconds = end.div_euclid(1_000_000) - now.div_euclid(1_000_000);
    seconds.clamp(0, i64::from(u32::MAX)) as u32
}

pub(super) fn crystal_prison(ctx: &ReducerContext, caster: u64, target: u64) {
    let Ok(unit) = crate::helpers::live_entity(ctx, target) else {
        return;
    };
    if unit.dead
        || unit.is_player()
        || crate::creatures::pet::is_pet(target, unit.owner_guid, || {
            crate::creatures::guardian::is_guardian(ctx, target)
        })
    {
        return;
    }

    // Read the old timer before ForcedDespawn rolls the creature's next respawn.
    let respawn = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(target)
        .filter(|row| !crate::time::is_never(ctx, row.respawn_at))
        .map(|row| row.respawn_at.to_micros_since_unix_epoch());
    let seconds = prison_seconds(crate::time::now(ctx).to_micros_since_unix_epoch(), respawn);
    let prison = ObjectSummon {
        entry: 179644,
        seconds,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    let object = match prison.place_by_spell(
        ctx,
        (unit.map_id, unit.instance_id),
        crate::world::position(ctx, &unit),
        caster,
        23019,
    ) {
        Ok(object) => object,
        Err(err) => {
            log::info!("Crystal Prison could not replace {target}: {err}");
            return;
        }
    };
    let _ = crate::creatures::eventai::mobility::force_despawn(ctx, target, 0);
    crate::native::object::spawn_anim(ctx, object.guid);
}

fn mug_walk(to: (f32, f32, f32)) -> crate::creatures::leg::ScriptedMove {
    crate::creatures::leg::ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: false,
        inform_point: Some(1),
    }
}

fn drunk_mug() -> ObjectSummon {
    ObjectSummon {
        entry: 165738,
        seconds: 30,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    }
}

pub(super) fn mug(ctx: &ReducerContext, spell: u32, caster: u64, original: u64, target: u64) {
    use crate::game_gameobject;
    use crate::world::Position;
    let units = ctx.db.game_world_entity();
    let Some(drinker) = units
        .guid()
        .find(target)
        .filter(|u| !u.dead && !u.is_player())
    else {
        return;
    };
    let partition = (drinker.map_id, drinker.instance_id);
    let objects = ctx.db.game_gameobject();
    let mug = if spell == 14813 {
        if crate::spell::has_aura(ctx, target, 14823) {
            return;
        }
        objects
            .guid()
            .find(original)
            .filter(|go| !go.despawned && (go.map_id, go.instance_id) == partition)
    } else {
        let Some(source) = units
            .guid()
            .find(caster)
            .filter(|u| (u.map_id, u.instance_id) == partition)
        else {
            return;
        };
        let at = crate::world::position(ctx, &source);
        let candidates = objects
            .by_template_scope()
            .filter((165578u32, source.map_id, source.instance_id))
            .filter(|go| !go.despawned);
        crate::gameobject::nearest_object(
            candidates,
            [at.x, at.y, at.z],
            3.0 + crate::combat::reach::bounding_radius(ctx, &source) - 0.389,
        )
    };
    let Some(mug) = mug else { return };
    let at = crate::world::position(ctx, &drinker);
    let center = Position {
        x: mug.x,
        y: mug.y,
        z: mug.z,
        orientation: (at.y - mug.y).atan2(at.x - mug.x),
    };
    let reach = 0.389 + 0.5 + crate::combat::reach::bounding_radius(ctx, &drinker);
    let to = if at.dist_2d_sq(&center) < reach * reach {
        at.point()
    } else {
        crate::world::near_point(ctx, mug.guid, center, 0.389, &drinker, 0.5)
    };
    if let Err(err) = mug_walk(to).start(ctx, target) {
        log::info!("Mug spell {spell}: {err}");
    }
    if spell == 14813 {
        if let Err(err) = drunk_mug().place(ctx, caster) {
            log::info!("Dark Iron Drunk Mug: {err}");
        }
    }
}

pub(super) fn sand_trap(
    ctx: &ReducerContext,
    caster: u64,
    effect: &SpellEffect,
    execute: &mut Vec<ExecuteLog>,
) {
    let Ok(unit) = crate::helpers::live_entity(ctx, caster) else {
        return;
    };
    if unit.is_player() {
        return;
    }
    let Some(target) = super::threat::random_attacker(ctx, caster, caster)
        .and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
    else {
        return;
    };
    let mut at = crate::world::position(ctx, &target);
    at.orientation = 0.0;
    let trap = ObjectSummon {
        entry: 180647,
        seconds: 0,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    match trap.place_at(ctx, (unit.map_id, unit.instance_id), at, caster, [0.0; 4]) {
        Ok(go) => execute.extend(summon_log(
            effect.p1,
            crate::gameobject::script::client_id(ctx, &go),
        )),
        Err(err) => log::info!("Sand Trap summon failed: {err}"),
    }
}

pub(super) const FIENDS: [(u32, i8); 3] = [(25681, 0), (25682, 2), (25683, -2)];

pub(super) fn mana_fiends(ctx: &ReducerContext, caster: u64) {
    let Ok(unit) = crate::helpers::live_entity(ctx, caster) else {
        return;
    };
    for (id, turns) in FIENDS {
        let mut at = location(ctx, &unit, 0, SummonDespawn::WithCorpse);
        offset(ctx, &unit, &mut at, turns, 10.0, None);
        let mut request = super::CastRequest::new(caster, id, unit.level as u8, caster);
        request.dest = Some((at.x, at.y, at.z));
        if let Err(err) = super::cast_trigger_request(ctx, &request) {
            log::info!("Mana Fiend cast {id} failed: {err}");
        }
    }
}

pub(super) fn hatch(nearby: bool, roll: impl FnOnce(u32) -> u32) -> bool {
    !nearby && roll(99) < 20
}

pub(super) fn harvest_egg(
    ctx: &ReducerContext,
    caster: u64,
    effect: &SpellEffect,
    execute: &mut Vec<ExecuteLog>,
) {
    let Ok(unit) = crate::helpers::live_entity(ctx, caster) else {
        return;
    };
    // Effect two must see any creature just summoned by effect one.
    let range = 10.0 + crate::combat::reach::bounding_radius(ctx, &unit);
    let nearby = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(3503u32)
        .any(|other| {
            !other.dead
                && crate::helpers::in_same_partition(&other, unit.map_id, unit.instance_id)
                && crate::world::distance_sq(ctx, &unit, &other)
                    < (range + crate::combat::reach::bounding_radius(ctx, &other)).powi(2)
        });
    if hatch(nearby, |max| super::caster_roll(ctx, caster, max)) {
        place(
            ctx,
            (caster, caster),
            None,
            effect,
            Summon::Wild(3503, None),
            None,
            execute,
        );
    }
}

pub(super) fn merge_oozes(ctx: &ReducerContext, caster: u64, target: u64) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|u| !u.is_player())
    else {
        return;
    };
    let at = location(ctx, &unit, 420_000, SummonDespawn::TimedOrDead);
    if let Err(err) = place_temporary_summon(ctx, &unit, 9621, at) {
        log::info!("Merging Oozes summon failed: {err}");
    }
    crate::creatures::despawn_creature_entity(ctx, caster);
    if target != caster {
        crate::creatures::despawn_creature_entity(ctx, target);
    }
}

#[cfg(test)]
mod tests {
    use super::{child, drunk_mug, mug_walk, object_seconds, prison_seconds, Summon::*};

    #[test]
    fn camp_traps_summon_the_matching_spawner_at_the_finder() {
        assert_eq!(child(28186), Some(Wild(16336, None)));
        assert_eq!(child(27883), Some(Wild(16306, None)));
        assert_eq!(child(28187), Some(Wild(16338, None)));
    }

    #[test]
    fn eranikus_whisper_draws_from_all_eight_lines_only_for_poison_cloud() {
        assert_eq!(super::eranikus_line(12766, || 0), Some(4438));
        assert_eq!(super::eranikus_line(12766, || 7), Some(4445));
        assert_eq!(super::eranikus_line(28561, || unreachable!()), None);
    }

    #[test]
    fn corrupt_forces_of_nature_summons_celebras_guardians() {
        assert_eq!(child(21968), Some(Guardian(13743)));
        assert_eq!(child(21807), None);
        assert_eq!(child(12747), None);
    }

    #[test]
    fn zumrah_and_antusul_summon_distinct_guardians() {
        assert_eq!(child(11088), Some(Guardian(7786)));
        assert_eq!(child(11894), Some(Guardian(8156)));
        assert_eq!(child(11086), None);
    }

    #[test]
    fn demon_portal_child_summons_one_wild_felguard_at_the_portal() {
        assert_eq!(child(22391), None);
        assert_eq!(child(22392), Some(Wild(14101, None)));
    }

    #[test]
    fn finkle_appears_at_the_skinners_front_left_as_a_wild_summon() {
        assert_eq!(child(28240), Some(Wild(16363, None)));
        assert_eq!(child(16710), Some(Wild(10776, Some(1))));
        assert_eq!(child(28561), Some(Wild(16474, Some(1))));
    }

    #[test]
    fn both_mug_scripts_walk_to_point_one_and_the_dark_iron_object_lasts_thirty_seconds() {
        let walk = mug_walk((1.0, 2.0, 3.0));
        assert_eq!(walk.to, (1.0, 2.0, 3.0));
        assert!(!walk.run);
        assert_eq!(walk.inform_point, Some(1));
        assert_eq!((drunk_mug().entry, drunk_mug().seconds), (165738, 30));
    }

    #[test]
    fn crystal_prison_uses_only_the_timer_armed_before_capture() {
        assert_eq!(prison_seconds(1_900_000, None), 0);
        assert_eq!(prison_seconds(1_900_000, Some(0)), 0);
        assert_eq!(prison_seconds(1_900_000, Some(1_950_000)), 0);
        assert_eq!(prison_seconds(1_900_000, Some(6_100_000)), 5);
    }

    #[test]
    fn wild_objects_keep_the_tribute_entries_and_ice_block_lifetime() {
        assert_eq!(child(18987), Some(Object(177526)));
        assert_eq!(child(20494), Some(Object(177704)));
        assert_eq!(child(20495), child(20494));
        assert_eq!(object_seconds(20494, 30_999), 30);
        assert_eq!(child(24904), Some(Object(180517)));
        assert_eq!(child(28535), Some(Object(181247)));
        assert_eq!(object_seconds(28535, 12_000), 30);
        for (spell, entry) in (24101..=24108).zip([
            180206, 180209, 180208, 180207, 180210, 180211, 180214, 180213,
        ]) {
            assert_eq!(child(spell), Some(Object(entry)));
        }
    }

    #[test]
    fn bone_minions_take_cardinal_positions_and_mages_take_the_diagonals() {
        for (spell, direction) in (27690..=27693).zip([0, 4, -2, 2]) {
            assert_eq!(child(spell), Some(Wild(16119, Some(direction))));
        }
        for (spell, direction) in (27696..=27699).zip([1, -1, -3, 3]) {
            assert_eq!(child(spell), Some(Wild(16120, Some(direction))));
        }
        assert_eq!(child(27695), None);
        assert_eq!(child(23419), Some(Wild(14662, Some(1))));
        assert_eq!(child(23426), Some(Infernal));
        assert_eq!(child(9998), Some(Wild(7168, None)));
    }
}
