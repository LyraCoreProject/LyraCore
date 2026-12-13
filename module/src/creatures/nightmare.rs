//! vmangos world/dragons_of_nightmare combat callbacks. Temporary summons
//! retain their summoner through game_creature_ai_summon_origin.
use super::eventai::mobility::{remove_guardians, SummonDespawn};
use super::spell_list::game_creature_spell_list_state;
use super::{place_temporary_summon, SummonLocation};
use crate::world::Position;
use crate::{game_aura, game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
use spacetimedb::{log, ReducerContext};

pub(super) const SHADE_SPELLS: [u32; 3] = [24841, 24842, 24843];

fn location(at: Position, lifetime_ms: u32, despawn: SummonDespawn) -> SummonLocation {
    SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms,
        despawn,
    }
}

pub(super) fn druid(ctx: &ReducerContext, guid: u64, target: Option<u64>) {
    let Some(boss) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let mut at = crate::world::position(ctx, &boss);
    at.orientation = 0.0;
    // ScriptedAI::DoSpawnCreature forwards the literal 30 in milliseconds.
    let spawn = location(at, 30, SummonDespawn::TimedOutOfCombat);
    match place_temporary_summon(ctx, &boss, 15260, spawn) {
        Ok(druid) => {
            if let Some(target) = target {
                crate::threat::add_threat(ctx, druid, target, 0);
                crate::combat::answer_creature_help(ctx, druid, target);
            }
        }
        Err(error) => log::warn!("Ysondre {guid} could not summon druid: {error}"),
    }
}

fn spirit_location(at: Position) -> SummonLocation {
    location(at, 60000, SummonDespawn::TimedOrDead)
}

fn copy_appearance(shade: &mut WorldEntity, player: &WorldEntity) {
    shade.unit_bytes_0 = player.unit_bytes_0;
    shade.native_display_id = player.native_display_id;
    shade.display_id = player.display_id;
}

pub(super) fn draw_spirit(ctx: &ReducerContext, caster: u64, player: &WorldEntity) {
    if !player.is_player() {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(lethon) = units
        .guid()
        .find(caster)
        .filter(|c| !c.is_player() && c.entry == 14888)
    else {
        return;
    };
    let spawn = spirit_location(crate::world::position(ctx, player));
    match place_temporary_summon(ctx, &lethon, 15261, spawn) {
        Ok(guid) => {
            if let Some(mut shade) = units.guid().find(guid) {
                copy_appearance(&mut shade, player);
                shade.update(ctx);
            }
        }
        Err(error) => log::warn!("Lethon {caster} could not summon spirit shade: {error}"),
    }
}

// SpellRadius 13 is 10 yards, SpellDuration 6 is ten minutes. These
// destination summons fall outside the importer's self-target guardian shape.
fn shade_position(at: Position, spell: u32) -> Position {
    use std::f32::consts::FRAC_PI_2;
    let angle = at.orientation
        + match spell {
            24841 => FRAC_PI_2,
            24842 => -FRAC_PI_2,
            24843 => 0.0,
            _ => unreachable!(),
        };
    Position {
        x: at.x + 10.0 * angle.cos(),
        y: at.y + 10.0 * angle.sin(),
        orientation: -at.orientation,
        ..at
    }
}

pub(super) fn summon_shade(ctx: &ReducerContext, boss: &WorldEntity, spell: u32) {
    let at = crate::world::position(ctx, boss);
    // All three triggered casts have SpellVisual 2639.
    crate::native::spell::instant_cast(ctx, boss.guid, spell, boss.guid);
    let mut dest = shade_position(at, spell);
    dest.z = crate::terrain::snap_z(ctx, boss.map_id, boss.instance_id, dest.x, dest.y, at.z);
    if let Some([x, y, z]) = crate::vmap::collision_ray(
        ctx,
        boss.map_id,
        boss.instance_id,
        [at.x, at.y, at.z + 1.0],
        [dest.x, dest.y, dest.z + 1.0],
    ) {
        // MovePositionToFirstCollision stops one yard short of the obstacle.
        let distance = (x - at.x).hypot(y - at.y);
        let scale = (distance - 1.0).max(0.0) / distance.max(1.0);
        dest.x = at.x + (x - at.x) * scale;
        dest.y = at.y + (y - at.y) * scale;
        dest.z =
            crate::terrain::snap_z(ctx, boss.map_id, boss.instance_id, dest.x, dest.y, z - 1.0);
    }
    let spawn = location(dest, 600000, SummonDespawn::TimedOrCorpse);
    match super::eventai::place_guardian(ctx, boss, 15302, spawn, ctx.random()) {
        Ok(shade) => {
            if boss.target_guid != 0 {
                crate::combat::answer_creature_help(ctx, shade, boss.target_guid);
            }
        }
        Err(error) => log::warn!("Taerar {} could not summon shade: {error}", boss.guid),
    }
}

fn shed(ctx: &ReducerContext, guid: u64, spell: u32) {
    let rows = ctx
        .db
        .game_aura()
        .by_target()
        .filter(&guid)
        .filter(|a| a.spell_id == spell)
        .collect();
    crate::spell::shed_auras(ctx, rows);
}

pub(super) fn banish(ctx: &ReducerContext, guid: u64, active: bool) {
    if !active {
        shed(ctx, guid, 24883);
    }
    if let Some(mut boss) = ctx.db.game_world_entity().guid().find(guid) {
        if active {
            boss.unit_flags |= NOT_SELECTABLE;
        } else {
            boss.unit_flags &= !NOT_SELECTABLE;
        }
        boss.update(ctx);
    }
}

pub(super) fn evade(ctx: &ReducerContext, boss: &WorldEntity) {
    if boss.entry == 14890 {
        banish(ctx, boss.guid, false);
    }
    let _ = remove_guardians(ctx, boss.guid, 0);
    shed(ctx, boss.guid, 25041);
    if boss.entry == 14888 {
        shed(ctx, boss.guid, 24834);
    }
}

// Taerar's last two engagement slots are shared with the summon death hook.
pub(super) struct Banishment;

impl Banishment {
    pub(super) fn start(slots: &mut [u64], now: u64) {
        *slots.last_chunk_mut::<2>().unwrap() = [now + 120000, 0];
    }

    pub(super) fn active(slots: &[u64]) -> bool {
        slots.last_chunk::<2>().is_some_and(|[end, _]| *end != 0)
    }

    pub(super) fn expired(slots: &mut [u64], now: u64) -> bool {
        let [end, deaths] = slots.last_chunk_mut::<2>().unwrap();
        if *end == 0 || now < *end {
            return false;
        }
        (*end, *deaths) = (0, 0);
        true
    }

    fn died(slots: &mut [u64]) -> bool {
        let Some([end, deaths]) = slots.last_chunk_mut::<2>() else {
            return false;
        };
        if *end == 0 {
            return false;
        }
        *deaths += 1;
        if *deaths != 3 {
            return false;
        }
        (*end, *deaths) = (0, 0);
        true
    }
}

pub(super) fn shade_died(ctx: &ReducerContext, guid: u64) {
    let states = ctx.db.game_creature_spell_list_state();
    let Some(mut state) = states.creature_guid().find(guid).filter(|s| s.list_id == 0) else {
        return;
    };
    if !Banishment::active(&state.slot_ready_ms) {
        return;
    }
    let last = Banishment::died(&mut state.slot_ready_ms);
    states.creature_guid().update(state);
    if last {
        banish(ctx, guid, false);
        let _ = remove_guardians(ctx, guid, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lethon_copies_the_hit_players_pose_and_appearance_for_one_minute() {
        let mut player = WorldEntity::blank(3, 0, 0, [1.0, 2.0, 3.0, 0.9]);
        player.unit_bytes_0 = 0x0102_0304;
        player.native_display_id = 60;
        player.display_id = 700;
        let at = spirit_location(Position::stored(&player));
        assert_eq!([at.x, at.y, at.z, at.orientation], [1.0, 2.0, 3.0, 0.9]);
        assert_eq!(at.despawn, SummonDespawn::TimedOrDead);
        assert_eq!(at.lifetime_ms, 60000);
        let mut shade = WorldEntity::blank(4, 0, 0, [0.0; 4]);
        copy_appearance(&mut shade, &player);
        assert_eq!(
            (
                shade.unit_bytes_0,
                shade.native_display_id,
                shade.display_id
            ),
            (0x0102_0304, 60, 700)
        );
        assert_eq!(shade.guid, 4);
    }

    #[test]
    fn taerar_places_shades_relative_to_his_heading_and_counts_only_active_deaths() {
        let origin = Position {
            x: 3.0,
            y: 1.0,
            z: 8.0,
            orientation: std::f32::consts::FRAC_PI_2,
        };
        for (spell, (x, y)) in SHADE_SPELLS
            .into_iter()
            .zip([(-7.0, 1.0), (13.0, 1.0), (3.0, 11.0)])
        {
            let at = shade_position(origin, spell);
            assert_eq!(at.orientation, -origin.orientation);
            assert!((at.x - x).abs() < 0.001 && (at.y - y).abs() < 0.001);
        }
        let mut slots = [50, 0, 0];
        assert!(!Banishment::died(&mut slots));
        Banishment::start(&mut slots, 10);
        assert!(!Banishment::died(&mut slots));
        assert!(Banishment::expired(&mut slots, 120010));
        Banishment::start(&mut slots, 130000);
        assert!(!Banishment::died(&mut slots));
        assert!(!Banishment::died(&mut slots));
        assert!(Banishment::died(&mut slots));
        assert_eq!(slots, [50, 0, 0]);
        assert!(!Banishment::died(&mut slots));
    }
}
