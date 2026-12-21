//! boss_razuvious.cpp and boss_thaddius.cpp.
use super::*;
use crate::{
    creatures::{
        cycle,
        eventai::mobility::{game_creature_ai_summon_origin, SummonDespawn},
        place_temporary_summon, SummonLocation,
    },
    threat,
};

pub(super) const INSTRUCTOR: u32 = 16061;
const UNDERSTUDY: u32 = 16803;
pub(super) const STALAGG: u32 = 15929;
const FEUGEN: u32 = 15930;
pub(super) const PULL_MS: u64 = 20500;

fn positions() -> [SummonLocation; 4] {
    [
        (2757.48, -3111.52, 3.92699),
        (2762.05, -3084.47, 2.1293),
        (2778.91, -3114.14, 5.28835),
        (2781.87, -3088.19, 0.907571),
    ]
    .map(|(x, y, orientation)| SummonLocation {
        x,
        y,
        z: 267.768,
        orientation,
        lifetime_ms: 60000,
        despawn: SummonDespawn::CorpseTimed,
    })
}

pub(crate) fn reached_home(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        if unit.map_id == 533 && unit.entry == GUARDIAN && !unit.is_player() {
            crate::creatures::despawn_creature_entity(ctx, guid);
        } else {
            respawn(ctx, &unit);
        }
    }
}

fn replace(boss: &WorldEntity, add: &WorldEntity, summoner: Option<u64>) -> bool {
    add.entry == UNDERSTUDY
        && add.instance_id == boss.instance_id
        && add.map_id == boss.map_id
        && summoner == Some(boss.guid)
}

pub(super) fn respawn(ctx: &ReducerContext, boss: &WorldEntity) {
    if boss.map_id != 533 || boss.instance_id == 0 || boss.dead {
        return;
    }
    if boss.entry == THADDIUS {
        platforms(ctx, boss);
        return;
    }
    if boss.entry != INSTRUCTOR {
        return;
    }
    let units = ctx.db.game_world_entity();
    let origins = ctx.db.game_creature_ai_summon_origin();
    let old: Vec<_> = units
        .by_entry()
        .filter(UNDERSTUDY)
        .filter(|u| {
            replace(
                boss,
                u,
                origins
                    .creature_guid()
                    .find(u.guid)
                    .map(|r| r.summoner_guid),
            )
        })
        .map(|u| u.guid)
        .collect();
    for guid in old {
        crate::creatures::despawn_creature_entity(ctx, guid);
    }
    for location in positions() {
        if let Ok(guid) = place_temporary_summon(ctx, boss, UNDERSTUDY, location) {
            if let Some(mut add) = units.guid().find(guid) {
                add.emote_state = 333;
                add.update(ctx);
            }
        }
    }
}

// Both rows for a given tank must be read before changing either one.
fn exchange(
    a: u64,
    b: u64,
    first: u64,
    second: u64,
    mut read: impl FnMut(u64, u64) -> i64,
    mut credit: impl FnMut(u64, u64, i64),
) {
    for tank in [first, second] {
        let delta = read(b, tank) - read(a, tank);
        credit(a, tank, delta);
        credit(b, tank, -delta);
        if first == second {
            break;
        }
    }
}

fn pull(ctx: &ReducerContext, stalagg: &WorldEntity, first: u64) -> Option<()> {
    let units = ctx.db.game_world_entity();
    let feugen = units.by_entry().filter(FEUGEN).find(|u| {
        !u.dead && u.health != 0 && crate::helpers::in_same_partition(u, 533, stalagg.instance_id)
    })?;
    let second = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(feugen.guid)?
        .target_guid;
    units.guid().find(second).filter(|u| !u.dead)?;
    exchange(
        stalagg.guid,
        feugen.guid,
        first,
        second,
        |boss, tank| threat::threat_of(ctx, boss, tank),
        |boss, tank, delta| threat::credit_threat(ctx, boss, tank, delta),
    );
    for (boss, target) in [(stalagg, second), (&feugen, first)] {
        spell::interrupt_scripted(ctx, boss.guid, 0, true);
        cast(
            ctx,
            boss,
            28337,
            target,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
    cycle::direct_attack(ctx, stalagg.guid, second);
    cycle::direct_attack(ctx, feugen.guid, first);
    Some(())
}

pub(super) fn magnetic_pull(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    victim: u64,
    now: u64,
    due: u64,
) -> u64 {
    if now < due {
        due
    } else if pull(ctx, unit, victim).is_some() {
        now + PULL_MS
    } else {
        now + 100
    }
}

#[test]
fn razuvious_replaces_only_his_own_four_understudies() {
    let boss = WorldEntity::blank(11, 533, 1, [0.; 4]);
    let mut add = WorldEntity::blank(12, 533, 1, [0.; 4]);
    add.entry = UNDERSTUDY;
    assert!(replace(&boss, &add, Some(11)));
    assert!(!replace(&boss, &add, None));
    assert!(!replace(&boss, &add, Some(10)));
    add.instance_id = 2;
    assert!(!replace(&boss, &add, Some(11)));
    let group = positions();
    assert_eq!(group.len(), 4);
    assert_eq!(group[1].x, 2762.05);
    assert!(group
        .iter()
        .all(|p| p.lifetime_ms == 60000 && matches!(p.despawn, SummonDespawn::CorpseTimed)));
}

#[test]
fn magnetic_pull_exchanges_both_tanks_threat_including_negative_deltas() {
    let original = [[70, 5, 8], [0, 92, 11]];
    let mut changed = original;
    exchange(
        0,
        1,
        0,
        1,
        |a, b| original[a as usize][b as usize],
        |a, b, delta| changed[a as usize][b as usize] += delta,
    );
    assert_eq!(changed, [[0, 92, 8], [70, 5, 11]]);
    assert_eq!(PULL_MS, 20500);
}

pub(super) const COIL: u32 = 16218;

fn manual((x, y, z, orientation): (f32, f32, f32, f32)) -> SummonLocation {
    SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 0,
        despawn: SummonDespawn::Manual,
    }
}

fn platforms(ctx: &ReducerContext, boss: &WorldEntity) {
    use crate::creatures::eventai::{self, MovementOperation, MovementSwitch};
    let units = ctx.db.game_world_entity();
    let origins = ctx.db.game_creature_ai_summon_origin();
    for entry in [STALAGG, FEUGEN, COIL] {
        let old: Vec<_> = units
            .by_entry()
            .filter(entry)
            .filter(|u| {
                u.instance_id == boss.instance_id
                    && origins
                        .creature_guid()
                        .find(u.guid)
                        .is_some_and(|r| r.summoner_guid == boss.guid)
            })
            .map(|u| u.guid)
            .collect();
        for guid in old {
            crate::creatures::despawn_creature_entity(ctx, guid);
        }
    }
    for (entry, add, coil) in [
        (
            STALAGG,
            (3449.03, -2934.74, 312.18, 5.41),
            (3487.10, -2911.50, 319.526, 0.),
        ),
        (
            FEUGEN,
            (3508.85, -2994.08, 312.18, 2.33),
            (3527.81, -2952.38, 319.526, 0.),
        ),
    ] {
        let Ok(add) = place_temporary_summon(ctx, boss, entry, manual(add)) else {
            continue;
        };
        let Ok(guid) = place_temporary_summon(ctx, boss, COIL, manual(coil)) else {
            continue;
        };
        let Some(unit) = units.guid().find(guid) else {
            continue;
        };
        eventai::mobility::change_state(ctx, guid, |s| {
            s.react_state = 0;
            s.set_encounter_melee(false);
        });
        eventai::movement::apply(
            ctx,
            guid,
            eventai::current_definition_revision(ctx, guid),
            MovementOperation::SetCombatMovement(MovementSwitch { enabled: false }),
        );
        arm_linked(ctx, &unit, 0, Some(add));
        chain(ctx, &unit, entry);
    }
}

fn chain(ctx: &ReducerContext, coil: &WorldEntity, entry: u32) {
    let id = if entry == STALAGG { 28096 } else { 28111 };
    cast(
        ctx,
        coil,
        id,
        coil.guid,
        spell::CreatureSpellStartMode::Direct,
    );
}

fn shock_due(distance: f32, now: u64, due: u64) -> u64 {
    if distance <= 60. {
        0
    } else if now >= due {
        now + 1501
    } else {
        due
    }
}

pub(super) fn coil(ctx: &ReducerContext, mut row: CreatureReaction, unit: &WorldEntity, now: u64) {
    let units = ctx.db.game_world_entity();
    let Some(add) = row.linked_unit.and_then(|guid| units.guid().find(guid)) else {
        return;
    };
    if combat::is_engaged(ctx, add.guid) && !combat::is_engaged(ctx, unit.guid) {
        crate::creatures::eventai::start_zone_combat(ctx, unit.guid);
    }
    let at = world::position(ctx, unit);
    let there = world::position(ctx, &add);
    let distance = (there.x - at.x).hypot(there.y - at.y)
        - bounding_radius(ctx, unit)
        - bounding_radius(ctx, &add);
    let next = shock_due(distance, now, row.due_ms);
    if next == 0 {
        if !spell::is_non_melee_spell_casting(ctx, unit.guid) {
            chain(ctx, unit, add.entry);
        }
    } else {
        spell::interrupt_scripted(ctx, unit.guid, 0, true);
        if row.due_ms == 0 {
            crate::creatures::ignatz::say_to(ctx, unit.guid, 12156, 0);
        }
        if next != row.due_ms {
            let nearest = threat::ranked(ctx, unit.guid)
                .into_iter()
                .filter_map(|(guid, _)| units.guid().find(guid))
                .filter(|p| {
                    p.is_player()
                        && !p.dead
                        && crate::helpers::in_same_partition(p, 533, unit.instance_id)
                })
                .map(|p| (at.dist_sq(&world::position(ctx, &p)), p.guid))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, guid)) = nearest {
                cast(
                    ctx,
                    unit,
                    28099,
                    guid,
                    spell::CreatureSpellStartMode::Triggered,
                );
            }
        }
    }
    if next != row.due_ms {
        row.due_ms = next;
        ctx.db.game_creature_reaction().creature_guid().update(row);
    }
}

#[test]
fn tesla_coils_break_only_beyond_sixty_horizontal_yards_and_repeat_shock() {
    assert_eq!(shock_due(60., 1000, 0), 0);
    assert_eq!(shock_due(60.1, 1000, 0), 2501);
    assert_eq!(shock_due(61., 2500, 2501), 2501);
    assert_eq!(shock_due(61., 2501, 2501), 4002);
    assert_eq!(shock_due(59., 2502, 4002), 0);
}
