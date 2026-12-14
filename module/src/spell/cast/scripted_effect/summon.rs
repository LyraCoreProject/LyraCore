//! Child spells whose imported scripted effect has no template entry or directional target.
mod shredder;

use std::f32::consts::FRAC_PI_4;

use spacetimedb::{log, ReducerContext};

use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::gameobject::script::ObjectSummon;
use crate::{game_creature_spawn, game_spell, game_world_entity, SpellEffect, WorldEntity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Summon {
    Object(u32),
    Wild(u32, Option<i8>),
    Guardian(u32),
    Infernal,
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

fn offset(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    at: &mut SummonLocation,
    turns: i8,
    radius: f32,
) {
    let angle = at.orientation + f32::from(turns) * FRAC_PI_4;
    let (sin, cos) = angle.sin_cos();
    let x = at.x + radius * cos;
    let y = at.y + radius * sin;
    let ground = |x, y| crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, at.z);
    let z = ground(x, y);
    let from = [at.x, at.y, at.z + 1.0];
    let to = [x, y, z + 1.0];
    if let Some(hit) = crate::vmap::collision_ray(ctx, unit.map_id, unit.instance_id, from, to) {
        let distance = ((hit[0] - at.x).hypot(hit[1] - at.y) - 1.0).max(0.0);
        at.x += distance * cos;
        at.y += distance * sin;
        at.z = ground(at.x, at.y);
    } else {
        (at.x, at.y, at.z) = (x, y, z);
    }
}

fn eranikus_line(spell: u32, roll: impl FnOnce() -> u32) -> Option<u32> {
    (spell == 12766).then(|| 4438 + roll())
}

pub(super) fn place(
    ctx: &ReducerContext,
    caster: u64,
    original: u64,
    effect: &SpellEffect,
    summon: Summon,
    dest: Option<(f32, f32, f32)>,
) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(effect.spell_id) else {
        return;
    };
    let duration = spell.duration_ms;
    let result = match summon {
        Summon::Object(entry) => {
            let mut position = crate::world::position(ctx, &unit);
            if let Some((x, y, z)) = dest.filter(|_| matches!(effect.spell_id, 16447 | 17647)) {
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
            let mut point = crate::world::position(ctx, &unit);
            if entry == 165578 {
                let Some((x, y, z)) = dest else { return };
                (point.x, point.y, point.z) = (x, y, z);
            }
            // EffectSummonObjectWild leaves the object unowned.
            object
                .place_at(ctx, (unit.map_id, unit.instance_id), point, 0, [0.0; 4])
                .map(drop)
        }
        Summon::Wild(entry, turns) => {
            let rule = if duration == 0 {
                SummonDespawn::WithCorpse
            } else {
                SummonDespawn::TimedDeath
            };
            let mut at = location(ctx, &unit, duration, rule);
            if let Some(turns) = turns {
                offset(ctx, &unit, &mut at, turns, effect.radius_yd);
            }
            // Summon Blizzard launches at the selected unit with encounter credit
            // retained by the parent caster.
            let credited = if effect.spell_id == 28561 && original != caster {
                ctx.db.game_world_entity().guid().find(original)
            } else {
                None
            };
            let summon = if let Some(spell) = shredder::possession(effect.spell_id) {
                crate::creatures::eventai::mobility::place_scripted_summon(
                    ctx, &unit, entry, at, spell,
                )
            } else {
                place_temporary_summon(ctx, credited.as_ref().unwrap_or(&unit), entry, at)
            };
            summon.map(|guid| {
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
            let mut at = location(ctx, &unit, duration, SummonDespawn::TimedOrCorpse);
            if let Some((x, y, z)) = dest {
                (at.x, at.y, at.z) = (x, y, z);
                at.orientation = -at.orientation;
            }
            if entry == 13743 {
                // EffectSummonGuardian checks the cap once for the whole cast.
                // The first guardian occupies the caster destination.
                let seed = ctx.random();
                let facing = unit.orientation;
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
                        );
                        spawn.orientation = facing;
                    }
                    if let Err(err) = crate::creatures::eventai::mobility::place_spell_guardian(
                        ctx,
                        &unit,
                        entry,
                        spawn,
                        seed,
                        effect.spell_id,
                    ) {
                        log::warn!("Celebras guardian: {err}");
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
            )
            .map(|guid| {
                // boss_doomrelAI::JustSummoned draws independently for each guardian.
                if unit.entry == crate::encounter::blackrock_depths::DOOMREL && entry == 8996 {
                    if let Some(target) = super::threat::random_attacker(ctx, caster, caster) {
                        crate::combat::arm_creature_engagement(ctx, guid, target, true);
                    }
                }
            })
        }
        Summon::Infernal => {
            let lifetime = if duration == 0 { 3_600_000 } else { duration };
            let mut at = location(ctx, &unit, lifetime, SummonDespawn::TimedCombatOrDead);
            let inferno = matches!(effect.spell_id, 1122 | 24670);
            let entry = if inferno {
                let Some((x, y, z)) = dest else { return };
                (at.x, at.y, at.z) = (x, y, z);
                effect.p0 as u32
            } else {
                14668
            };
            place_temporary_summon(ctx, &unit, entry, at).map(|guid| {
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

    // Living spawns normally have no armed respawn timer. Use one roll for
    // both the prison's expiry and the captured creature's return.
    let spawns = ctx.db.game_creature_spawn();
    let spawn = spawns.guid().find(target);
    let now = crate::time::now(ctx);
    let seconds = match &spawn {
        Some(row) if row.respawn_at > now && !crate::time::is_never(ctx, row.respawn_at) => {
            let remaining =
                row.respawn_at.to_micros_since_unix_epoch() - now.to_micros_since_unix_epoch();
            ((remaining + 999_999) / 1_000_000) as u32
        }
        Some(row) if row.respawn_secs != 0 || row.respawn_max_secs != 0 => {
            row.respawn_delays(ctx.random(), ctx.random()).1.max(1)
        }
        _ => (crate::combat::RESPAWN_MICROS / 1_000_000) as u32,
    };
    let prison = ObjectSummon {
        entry: 179644,
        seconds,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    let object = match prison.place_at(
        ctx,
        (unit.map_id, unit.instance_id),
        crate::world::position(ctx, &unit),
        caster,
        [0.; 4],
    ) {
        Ok(object) => object,
        Err(err) => {
            log::info!("Crystal Prison could not replace {target}: {err}");
            return;
        }
    };
    crate::native::object::spawn_anim(ctx, object.guid);
    crate::creatures::despawn_creature_entity(ctx, target);
    if let Some(mut row) = spawn {
        row.respawn_at =
            spacetimedb::Timestamp::from_micros_since_unix_epoch(object.respawn_at_micros as i64);
        row.despawn_at = crate::time::timer_never(ctx);
        crate::creatures::population::reroll_dead_members_place(ctx, &mut row);
        spawns.guid().update(row);
    }
}

pub(super) fn sand_trap(ctx: &ReducerContext, caster: u64) {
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
    if let Err(err) = trap.place_at(ctx, (unit.map_id, unit.instance_id), at, caster, [0.0; 4]) {
        log::info!("Sand Trap summon failed: {err}");
    }
}

pub(super) const FIENDS: [(u32, i8); 3] = [(25681, 0), (25682, 2), (25683, -2)];

pub(super) fn mana_fiends(ctx: &ReducerContext, caster: u64) {
    let Ok(unit) = crate::helpers::live_entity(ctx, caster) else {
        return;
    };
    for (id, turns) in FIENDS {
        let mut at = location(ctx, &unit, 0, SummonDespawn::WithCorpse);
        offset(ctx, &unit, &mut at, turns, 10.0);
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

pub(super) fn harvest_egg(ctx: &ReducerContext, caster: u64, effect: &SpellEffect) {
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
        place(ctx, caster, caster, effect, Summon::Wild(3503, None), None);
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
    use super::{child, object_seconds, Summon::*};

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
