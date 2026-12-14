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
fn destination(at: Position, spell: u32) -> Position {
    use std::f32::consts::FRAC_PI_2;
    let angle = at.orientation
        + match spell {
            24841 | 24814 => FRAC_PI_2,
            24842 | 24813 => -FRAC_PI_2,
            24843 | 24776 => 0.0,
            _ => unreachable!(),
        };
    // SpellRadius 9 for Summon Player, 13 for the guardian destinations.
    let radius = if spell == 24776 { 20.0 } else { 10.0 };
    Position {
        x: at.x + radius * angle.cos(),
        y: at.y + radius * angle.sin(),
        orientation: if spell == 24776 {
            (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        } else {
            -at.orientation
        },
        ..at
    }
}

fn landing(ctx: &ReducerContext, boss: &WorldEntity, spell: u32) -> Position {
    let at = crate::world::position(ctx, boss);
    let mut dest = destination(at, spell);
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
    dest
}

pub(super) fn summon_guardian(ctx: &ReducerContext, boss: &WorldEntity, spell: u32) {
    let dest = landing(ctx, boss, spell);
    if matches!(spell, 24813 | 24814) {
        let spawn = location(dest, 120000, SummonDespawn::TimedOrCorpse);
        match super::eventai::place_guardian(ctx, boss, 15224, spawn, ctx.random()) {
            Ok(guid) => reset_fog(ctx, guid),
            Err(error) => log::warn!("Dragon {} could not summon fog: {error}", boss.guid),
        }
        return;
    }
    crate::native::spell::instant_cast(ctx, boss.guid, spell, boss.guid);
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

pub(super) fn summon_player(ctx: &ReducerContext, boss: &WorldEntity, target: u64) -> bool {
    let Some(mut victim) = ctx.db.game_world_entity().guid().find(target).filter(|u| {
        !u.dead && !u.is_flying() && u.map_id == boss.map_id && u.instance_id == boss.instance_id
    }) else {
        return false;
    };
    let dest = landing(ctx, boss, 24776);
    if victim.is_player() {
        return crate::world::leap(ctx, target, boss.map_id, boss.instance_id, dest.pose()).is_ok();
    }
    let clock = crate::world::MoveClock::realm(ctx, &victim, crate::time::now_ms_u32(ctx));
    victim.place(dest.x, dest.y, dest.z, clock).unexplored();
    victim.turn(dest.orientation);
    victim.leg_ends_ms = 0;
    super::leg::park_facing(ctx, &victim, dest.orientation);
    victim.update(ctx);
    true
}

pub(super) fn reset_fog(ctx: &ReducerContext, guid: u64) {
    super::eventai::mobility::change_state(ctx, guid, |s| {
        s.fog_retarget_ms = 0;
        s.react_state = super::pet::REACT_AGGRESSIVE;
    });
    if crate::spell::has_aura(ctx, guid, 24777) {
        return;
    }
    let Some(fog) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let _ = crate::spell::start_creature_spell(
        ctx,
        crate::spell::CreatureSpellStart {
            caster_guid: guid,
            caster_level: fog.level as u8,
            spell_id: 24777,
            mode: crate::spell::CreatureSpellStartMode::Triggered,
            target: crate::spell::CreatureSpellTarget::Unit(guid),
            interrupt_previous: false,
            admission: crate::spell::CreatureSpellCasterAdmission::Living,
        },
    );
}

fn fog_deadline(
    now: u64,
    due: u64,
    changed: bool,
    contact: bool,
    roll: impl FnOnce() -> u64,
) -> u64 {
    if contact {
        now + 4000 + roll() % 4001
    } else if changed {
        now + 6000 + roll() % 4001
    } else {
        due
    }
}

pub(super) fn update_fogs(ctx: &ReducerContext, scope: &super::TickScope) {
    for fog in ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(&15224u32)
        .filter(|u| !u.dead && u.owner_guid != 0 && scope.owns(u.guid, u.instance_id))
    {
        update_fog(ctx, &fog);
    }
}

fn update_fog(ctx: &ReducerContext, fog: &WorldEntity) {
    use crate::{game_creature_ai_state, game_melee_attack};
    let now = crate::time::now_ms(ctx);
    let due = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(fog.guid)
        .map_or(0, |s| s.fog_retarget_ms);
    let units = ctx.db.game_world_entity();
    let old = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(fog.guid)
        .map(|row| row.target_guid);
    let mut victim = old;
    if now >= due {
        let players: Vec<_> = crate::threat::ranked(ctx, fog.owner_guid)
            .into_iter()
            .filter_map(|(guid, _)| units.guid().find(guid))
            .filter(|u| {
                u.is_player()
                    && !u.godmode
                    && !u.dead
                    && u.map_id == fog.map_id
                    && u.instance_id == fog.instance_id
            })
            .collect();
        if !players.is_empty() {
            let target = players[ctx.random::<u32>() as usize % players.len()].guid;
            if Some(target) != old {
                if let Some(source_guid) = old {
                    crate::threat::scale_selected_threat(
                        ctx,
                        crate::threat::ScaleSelectedThreat {
                            creature_guid: fog.guid,
                            source_guid,
                            percent: -100,
                        },
                    );
                }
                super::pet::take_victim(ctx, fog.guid, target);
                victim = Some(target);
            }
        }
    }
    let contact = victim
        .and_then(|guid| units.guid().find(guid))
        .is_some_and(|u| {
            let reach = 0.5
                + crate::combat::reach::bounding_radius(ctx, fog)
                + crate::combat::reach::bounding_radius(ctx, &u);
            crate::world::position(ctx, fog).dist_sq(&crate::world::position(ctx, &u))
                < reach * reach
        });
    let next = fog_deadline(now, due, victim != old, contact, || ctx.random());
    if next != due {
        super::eventai::mobility::change_state(ctx, fog.guid, |s| s.fog_retarget_ms = next);
    }
}

#[test]
fn fog_retries_unchanged_targets_and_refreshes_the_shorter_delay_on_contact() {
    assert_eq!(fog_deadline(100, 90, false, false, || unreachable!()), 90);
    assert_eq!(fog_deadline(100, 90, true, false, || 4000), 10100);
    assert_eq!(fog_deadline(100, 90, true, true, || 0), 4100);
    assert_eq!(fog_deadline(200, 4100, false, true, || 4000), 8200);
}

#[test]
fn dragons_pull_the_victim_facing_back_and_summon_fogs_on_opposite_sides() {
    let at = Position {
        x: 0.,
        y: 0.,
        z: 1.,
        orientation: 0.,
    };
    let victim = destination(at, 24776);
    assert_eq!(victim.pose(), [20., 0., 1., std::f32::consts::PI]);
    assert_eq!(destination(at, 24813).y, -10.);
    assert_eq!(destination(at, 24814).y, 10.);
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
            let at = destination(origin, spell);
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
