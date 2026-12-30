//! Dire Maul trash callbacks and the outdoor Feralas arena in vmangos.
use super::{
    eventai::mobility::SummonDespawn,
    spell_list::{game_creature_spell_list_state, CreatureSpellListState},
    SummonLocation,
};
use crate::{
    combat::reach::bounding_radius,
    game_creature_ai_broadcast_text, game_world_entity,
    spell::{self, CreatureSpellStartMode::Direct},
    world::{self, MoveClock, Position},
    WorldEntity,
};
use lyracore_shared::chat::broadcast_chat::YELL;
use spacetimedb::{ReducerContext, Table};

fn burn_due(health: u32, max_health: u32) -> bool {
    health != 0 && health <= max_health / 20
}

// DamageTaken sees the health before the hit. The callback spends its one
// attempt even if an Arcane Bolt is still casting.
pub(crate) fn damage_taken(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != 11480
        || unit.map_id != 429
        || unit.instance_id == 0
        || !burn_due(unit.health, unit.max_health)
    {
        return;
    }
    let states = ctx.db.game_creature_spell_list_state();
    if let Some(mut row) = states.creature_guid().find(unit.guid) {
        if row.list_id != 0
            || row.slot_ready_ms.is_empty()
            || row.slot_ready_ms.get(1) == Some(&u64::MAX)
        {
            return;
        }
        row.slot_ready_ms.resize(2, 0);
        row.slot_ready_ms[1] = u64::MAX;
        states.creature_guid().update(row);
    } else {
        // Several hits can arrive before the first UpdateAI.
        let now = crate::time::now_ms(ctx);
        states.insert(CreatureSpellListState {
            creature_guid: unit.guid,
            list_id: 0,
            next_pass_ms: now,
            slot_ready_ms: vec![now + u64::from(ctx.random::<u32>() % 401), u64::MAX],
            holds_position: false,
            holds_melee: false,
            movement_released: false,
            victim_unreachable_ms: 0,
            cast_spell_id: 0,
            cast_ends_ms: 0,
        });
    }
    if !spell::is_non_melee_spell_casting(ctx, unit.guid) {
        super::ahnqiraj::cast(ctx, unit, 22936, unit.guid, Direct);
    }
}

fn formation_rate(before: f32, behind: f32) -> f32 {
    if before > 36.0 && behind < 32.0 {
        2.20
    } else if before < 32.0 && behind > 36.0 {
        1.00
    } else {
        1.79
    }
}

// Sample the formation when choosing the speed of a new walking leg.
/// The walk speed of these follows the others around it.
pub(crate) fn keeps_pace(unit: &WorldEntity) -> bool {
    unit.entry == 11484 && unit.map_id == 429 && unit.instance_id != 0
}

pub(crate) fn walk_rate(ctx: &ReducerContext, unit: &WorldEntity) -> Option<f32> {
    if !keeps_pace(unit) {
        return None;
    }
    let guid = unit.guid;
    if crate::combat::is_engaged(ctx, guid) {
        return Some(1.79);
    }
    let at = world::position(ctx, unit);
    let radius = bounding_radius(ctx, unit);
    let (mut before, mut behind) = (45.0_f32, 45.0_f32);
    for other in crate::helpers::area_candidates(
        ctx,
        unit.map_id,
        unit.instance_id,
        at.x,
        at.y,
        45.0 + 2.0 * radius,
    ) {
        if other.guid == guid || other.entry != 11484 {
            continue;
        }
        let pos = world::position(ctx, &other);
        let distance = at.dist_sq(&pos).sqrt() - radius - bounding_radius(ctx, &other);
        // It is the other creature's facing that determines the group.
        if crate::geometry::in_arc(
            pos.orientation,
            (at.x - pos.x, at.y - pos.y),
            std::f32::consts::PI,
        ) {
            behind = behind.min(distance);
        } else {
            before = before.min(distance);
        }
    }
    Some(formation_rate(before, behind))
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    match unit.entry {
        14325 if unit.map_id == 429 && unit.instance_id != 0 => {
            crate::encounter::dungeons::dialogue::say_by_guid(ctx, unit.guid, 9418);
        }
        entry => {
            if let Some(text) = arena_announcement(entry) {
                announce(ctx, unit, text);
            }
        }
    }
}

// Griniblix the Spectator yells as Mushgog, the Razza and Skarr engage.
fn arena_announcement(entry: u32) -> Option<u32> {
    match entry {
        11447 => Some(9502),
        11497 => Some(9504),
        11498 => Some(9507),
        _ => None,
    }
}

pub(crate) fn death(ctx: &ReducerContext, unit: &WorldEntity) {
    match unit.entry {
        14502 if unit.map_id == 429 && unit.instance_id != 0 => {
            // Effect 41 is a wild summon with unlimited duration and no spell focus.
            crate::native::spell::send_spell_go(ctx, unit.guid, 23159, unit.guid);
            let at = world::position(ctx, unit);
            let location = SummonLocation {
                x: at.x + 2. * at.orientation.cos(),
                y: at.y + 2. * at.orientation.sin(),
                z: at.z,
                orientation: at.orientation,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            };
            let _ = super::eventai::mobility::place_delayed_summon(
                ctx,
                unit.guid,
                unit.map_id,
                unit.instance_id,
                14504,
                location,
            );
        }
        11497 => announce(ctx, unit, 9505),
        11484 if unit.map_id == 429 && unit.instance_id != 0 => {
            super::ahnqiraj::cast(ctx, unit, 22939, unit.guid, Direct);
        }
        _ => {}
    }
}

fn announce(ctx: &ReducerContext, boss: &WorldEntity, text: u32) {
    if boss.map_id != 1 {
        return;
    }
    let at = world::position(ctx, boss);
    let radius = bounding_radius(ctx, boss);
    let speaker = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(14395u32)
        .filter(|u| {
            u.map_id == boss.map_id && u.instance_id == boss.instance_id && !u.dead && u.health != 0
        })
        .filter_map(|u| {
            let distance =
                at.dist_sq(&world::position(ctx, &u)).sqrt() - radius - bounding_radius(ctx, &u);
            (distance < 120.0).then_some((u, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.guid.cmp(&b.0.guid)));
    let Some((speaker, _)) = speaker else { return };
    // MonsterYell overrides the SAY default of broadcast texts 9505 and 9507.
    if let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(text) {
        let _ = crate::chat::apply_send_chat_to(
            ctx,
            speaker,
            0,
            YELL,
            line.language_id,
            line.male_text,
        );
    }
}

fn destination(boss: Position, victim: Position) -> Option<Position> {
    (victim.z > 142.0).then_some(Position {
        z: boss.z + 5.0,
        orientation: victim.orientation,
        ..boss
    })
}

pub(crate) fn arena_invoke(ctx: &ReducerContext, guid: u64, target: u64) -> bool {
    let entities = ctx.db.game_world_entity();
    let (Some(boss), Some(mut victim)) = (entities.guid().find(guid), entities.guid().find(target))
    else {
        return false;
    };
    if !matches!(boss.entry, 11497 | 11498)
        || boss.map_id != 1
        || victim.map_id != boss.map_id
        || victim.instance_id != boss.instance_id
        || boss.dead
        || victim.dead
    {
        return false;
    }
    let Some(at) = destination(world::position(ctx, &boss), world::position(ctx, &victim)) else {
        return false;
    };
    // SendSpellGo is visual only. Executing 25681 would summon a Mana Fiend.
    crate::native::spell::send_spell_go(ctx, guid, 25681, target);
    if victim.is_player() {
        let _ = world::leap(ctx, target, boss.map_id, boss.instance_id, at.pose());
    } else {
        victim
            .place(at.x, at.y, at.z, MoveClock::Unchanged)
            .unexplored();
        victim.turn(at.orientation);
        super::leg::park_facing(ctx, &victim.update(ctx), at.orientation);
    }
    true
}

#[test]
fn burn_checks_living_pre_hit_health_without_rounding_up() {
    assert!(burn_due(5, 100));
    assert!(!burn_due(5, 99));
    assert!(!burn_due(0, 100));
}

#[test]
fn formation_has_a_neutral_band_at_both_boundaries() {
    assert_eq!(formation_rate(45.0, 31.0), 2.20);
    assert_eq!(formation_rate(31.0, 45.0), 1.00);
    for (before, behind) in [(36.0, 31.0), (32.0, 45.0), (31.0, 31.0), (45.0, 45.0)] {
        assert_eq!(formation_rate(before, behind), 1.79);
    }
}

#[test]
fn invocation_tests_the_chosen_targets_height_and_keeps_its_facing() {
    let boss = Position {
        x: 1.0,
        y: 2.0,
        z: 130.0,
        orientation: 1.5,
    };
    let mut victim = Position {
        x: 3.0,
        y: 4.0,
        z: 142.0,
        orientation: 2.0,
    };
    assert_eq!(destination(boss, victim), None);
    victim.z += 0.1;
    assert_eq!(
        destination(boss, victim).unwrap().pose(),
        [1.0, 2.0, 135.0, 2.0]
    );
}

fn reaver_location(at: Position, radius: f32) -> SummonLocation {
    let near = Position {
        x: 495.395,
        y: 482.309,
        z: 29.4627,
        orientation: 6.267,
    };
    let spawn = if at.dist_sq(&near) < (75.0 + radius).powi(2) {
        near
    } else {
        Position {
            x: 633.437,
            y: 482.309,
            z: 29.4653,
            orientation: 3.198,
        }
    };
    SummonLocation {
        x: spawn.x,
        y: spawn.y,
        z: spawn.z,
        orientation: spawn.orientation,
        lifetime_ms: 300_000,
        despawn: SummonDespawn::TimedOrCorpse,
    }
}

pub(crate) fn call_reavers(ctx: &ReducerContext, guid: u64) {
    let Some(boss) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if boss.entry != 14325 || boss.map_id != 429 || boss.instance_id == 0 || boss.dead {
        return;
    }
    let at = reaver_location(world::position(ctx, &boss), bounding_radius(ctx, &boss));
    let _ = super::rest::play_emote(ctx, boss, 15, 0);
    let targets = crate::threat::ranked(ctx, guid);
    for _ in 0..2 {
        let Some(boss) = crate::pass::unit(ctx, guid) else {
            return;
        };
        if let Ok(add) = super::place_temporary_summon(ctx, &boss, 11450, at) {
            if !targets.is_empty() {
                let target = targets[ctx.random::<u32>() as usize % targets.len()].0;
                crate::threat::add_threat(ctx, add, target, 0);
                crate::combat::answer_creature_help(ctx, add, target);
            }
        }
    }
}

#[test]
fn kromcrush_calls_reavers_from_the_nearer_door_at_home() {
    let mut boss = Position {
        x: 495.395,
        y: 482.309,
        z: 29.4627,
        orientation: 0.0,
    };
    let near = reaver_location(boss, 1.0);
    assert_eq!(near.x, 495.395);
    assert_eq!(near.despawn, SummonDespawn::TimedOrCorpse);
    assert_eq!(near.lifetime_ms, 300_000);
    boss.x += 80.0;
    assert_eq!(reaver_location(boss, 1.0).x, 633.437);
}

#[test]
fn griniblix_announces_mushgog_razza_and_skarr_as_they_engage() {
    assert_eq!(arena_announcement(11447), Some(9502));
    assert_eq!(arena_announcement(11497), Some(9504));
    assert_eq!(arena_announcement(11498), Some(9507));
    assert_eq!(arena_announcement(14325), None);
}

use crate::creatures::{
    eventai::RelayFlagOperation::{Add, Remove},
    presentation::{apply_relay_npc_flags, apply_relay_unit_flags},
};
use crate::encounter::dungeons::{dialogue, dire_maul};
use lyracore_shared::constants::{
    npc_flags::{GOSSIP, QUESTGIVER},
    unit_flags::{IMMUNE_TO_NPC, IMMUNE_TO_PLAYER, NOT_SELECTABLE, SPAWNING},
};

#[allow(clippy::excessive_precision)]
const ESCAPE: &[(f32, f32, f32)] = &[
    (518.325, 542., -23.901),
    (470.225372, 542.596065, -25.363186),
    (465.367096, 542.843689, -23.911942),
    (453.346649, 544.004456, -23.900503),
    (435.055573, 542.503967, -18.395958),
    (412.700775, 537.009277, -18.343367),
    (401.076355, 524.250061, -12.787789),
    (390.540833, 502.830505, -12.675946),
    (386.112335, 483.01004, -7.232251),
    (385.963501, 442.606476, -7.193601),
    (385.531738, 416.619385, -1.703543),
    (385.355988, 375.94043, -1.623023),
    (385.6203, 350.467163, 3.82502),
];
const FENGUS: &[(f32, f32, f32)] = &[
    (501.971, 482.321, 29.463),
    (536.947, 535.784, 27.917),
    (533.41, 591.445, -4.755),
    (538.76, 540.026, -25.403),
    (386.963, 515.853, -12.788),
    (383.887, 258.61, 11.44),
];
const MENUS: [(u32, &str); 4] = [
    (6913,"Um, I'm taking some prisoners we found outside before the king for punishment."),
    (6915,"Er... that's how I found them. I wanted to show the king that they were a threat. Say Captain... I overhead Guard Fengus calling you a fat, useless knoll lover. "),
    (6914,"So, now that I'm the king... what have you got for me?!"),
    (6920,"This sounds like a task worthy of the new king!"),
];

pub(crate) fn captain_menu(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    second: bool,
) -> (u32, &'static str) {
    let king = dire_maul::tribute::data(ctx, unit.instance_id, 6) == Some(3);
    MENUS[2 * usize::from(king) + usize::from(second)]
}

pub(crate) fn captain_select(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != 429 || unit.instance_id == 0 || unit.npc_flags & GOSSIP == 0 {
        return;
    }
    if dire_maul::tribute::data(ctx, unit.instance_id, 6) == Some(3) {
        let _ = apply_relay_npc_flags(ctx, unit.guid, QUESTGIVER, Add);
        return;
    }
    dire_maul::suit_used(ctx, unit.instance_id);
    dialogue::say_by_guid(ctx, unit.guid, 9416);
    super::ahnqiraj::cast(ctx, unit, 15716, unit.guid, Direct);
    let _ = apply_relay_unit_flags(ctx, unit.guid, SPAWNING | NOT_SELECTABLE, Add);
    let _ = apply_relay_npc_flags(ctx, unit.guid, GOSSIP, Remove);
    advance_route(ctx, unit, 0);
}

pub(crate) fn free_knot(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_gameobject;
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.map_id == 429 && u.instance_id != 0 && u.entry == 14338)
    else {
        return false;
    };
    let at = world::position(ctx, &unit);
    if let Some((_, go)) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((179511u32, 429u32, unit.instance_id))
        .filter(|go| !go.despawned)
        .filter_map(|go| {
            let d = at.dist_sq(&Position {
                x: go.x,
                y: go.y,
                z: go.z,
                orientation: go.orientation,
            });
            (d < (20.0 + bounding_radius(ctx, &unit) + 0.388_888_9).powi(2)).then_some((d, go))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)))
    {
        let _ = crate::gameobject::remove_from_script(ctx, &go);
    }
    let _ = apply_relay_npc_flags(ctx, guid, GOSSIP | QUESTGIVER, Remove);
    advance_route(ctx, &unit, 0);
    true
}

pub(super) fn advance_route(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.map_id != 429 || unit.instance_id == 0 || unit.dead {
        return;
    }
    let path = match unit.entry {
        14338 => ESCAPE,
        14325 => FENGUS,
        _ => return,
    };
    if let Some(&to) = path.get(point as usize) {
        let movement = super::leg::ScriptedMove {
            to,
            run: unit.entry == 14325,
            travel_ms: 0,
            pathfinding: unit.entry == 14325 && point > 0,
            inform_point: Some(point + 1),
        };
        if let Err(error) = movement.start(ctx, unit.guid) {
            spacetimedb::log::warn!("Dire Maul point {point}: {error}");
        }
    } else if point as usize == path.len() {
        if unit.entry == 14338 {
            let _ = super::eventai::mobility::force_despawn(ctx, unit.guid, 5000);
        } else {
            dialogue::say_by_guid(ctx, unit.guid, 9424);
            let _ = apply_relay_unit_flags(ctx, unit.guid, SPAWNING | NOT_SELECTABLE, Remove);
            let _ = super::eventai::movement::apply(
                ctx,
                unit.guid,
                super::current_definition_revision(ctx, unit.guid),
                super::eventai::MovementOperation::SetHome(super::eventai::HomePosition::Current),
            );
        }
    }
}

fn catches(entry: u32, dist_sq: f32, padding: f32) -> bool {
    entry == 14323 && dist_sq < (2. + padding).powi(2)
}

pub(crate) fn fixed_traps(ctx: &ReducerContext) {
    use crate::{game_gameobject, game_threat};
    for mut guard in ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(14323u32)
        .filter(|u| u.map_id == 429 && u.instance_id != 0 && !u.dead)
    {
        let at = world::position(ctx, &guard);
        let padding = bounding_radius(ctx, &guard) + 0.388_888_9;
        let Some(go) = ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter((179512u32, 429u32, guard.instance_id))
            .find(|go| {
                !go.despawned
                    && catches(
                        guard.entry,
                        at.dist_sq(&Position {
                            x: go.x,
                            y: go.y,
                            z: go.z,
                            orientation: go.orientation,
                        }),
                        padding,
                    )
            })
        else {
            continue;
        };
        super::leg::stop(ctx, &mut guard);
        let guard = guard.update(ctx);
        crate::combat::engage::script_combat_stop(ctx, &guard);
        ctx.db.game_threat().by_creature().delete(guard.guid);
        super::eventai::movement::apply(
            ctx,
            guard.guid,
            super::current_definition_revision(ctx, guard.guid),
            super::eventai::MovementOperation::SetImmobilized(
                super::eventai::ImmobilizationInstruction {
                    enabled: true,
                    combat_only: false,
                },
            ),
        );
        let _ = apply_relay_unit_flags(
            ctx,
            guard.guid,
            SPAWNING | IMMUNE_TO_NPC | IMMUNE_TO_PLAYER,
            Add,
        );
        super::ahnqiraj::cast(
            ctx,
            &guard,
            22856,
            guard.guid,
            spell::CreatureSpellStartMode::Triggered,
        );
        crate::native::object::custom_anim(ctx, go.guid, 0);
        let _ = crate::gameobject::remove_from_script(ctx, &go);
    }
}
#[test]
fn fixed_trap_only_catches_slipkik_inside_two_surface_yards() {
    assert!(!catches(14321, 0., 1.));
    assert!(catches(14323, 8.99, 1.));
    assert!(!catches(14323, 9., 1.));
}
#[test]
fn knot_escapes_up_the_ramp_in_thirteen_legs() {
    assert_eq!(ESCAPE.len(), 13);
    assert_eq!(ESCAPE[0], (518.325, 542., -23.901));
    assert_eq!(ESCAPE[12], (385.6203, 350.46716, 3.82502));
}
#[test]
fn captain_has_distinct_king_dialogue_and_runs_six_legs_to_fengus() {
    assert_eq!(MENUS.map(|m| m.0), [6913, 6915, 6914, 6920]);
    assert_eq!(FENGUS.len(), 6);
    assert_eq!(FENGUS[5], (383.887, 258.61, 11.44));
}
