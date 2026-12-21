//! world_event_wareffort.cpp, npc_aqwar_cenarionhold_attackAI.
use super::*;
use crate::creatures::{
    eventai::{self, mobility::SummonDespawn, HomePose, HomePosition, MovementOperation},
    ignatz::say_to,
    leg::ScriptedMove,
    place_temporary_summon, SummonLocation,
};

pub(super) const FINSTER: u32 = 15878;
pub(super) const SAURFANG: u32 = 14720;
const HOLD: (f32, f32, f32) = (-6959.35, 940.41, 14.55);

fn attacker(roll: u32, x: u32, y: u32) -> (u32, SummonLocation) {
    // urand(0,5) includes both endpoints.
    let entry = if roll.is_multiple_of(6) { 15744 } else { 15743 };
    (
        entry,
        SummonLocation {
            x: -7067.77 + (x % 31) as f32 - 15.,
            y: 966.62 + (y % 31) as f32 - 15.,
            z: 4.56,
            orientation: 6.,
            lifetime_ms: 240000,
            despawn: SummonDespawn::CorpseTimed,
        },
    )
}

fn line(roll: u32) -> u32 {
    [11536, 11611, 11612, 11613][roll as usize % 4]
}

fn send(ctx: &ReducerContext, unit: &WorldEntity) {
    let (entry, mut at) = attacker(ctx.random(), ctx.random(), ctx.random());
    at.z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, at.x, at.y, at.z);
    let Ok(guid) = place_temporary_summon(ctx, unit, entry, at) else {
        return;
    };
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetHome(HomePosition::Provided(HomePose {
            x: HOLD.0.to_bits(),
            y: HOLD.1.to_bits(),
            z: HOLD.2.to_bits(),
            facing: 3f32.to_bits(),
        })),
    );
    let _ = ScriptedMove {
        to: HOLD,
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    }
    .start(ctx, guid);
}

// The constructor starts the counter at one and UpdateAI stops at twelve.
fn repeat(waves_sent: u8, now: u64) -> Option<u64> {
    (waves_sent < 11).then_some(now + 900000)
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    unit: &WorldEntity,
    now: u64,
) {
    if now < row.due_ms {
        return;
    }
    for _ in 0..10 {
        send(ctx, unit);
    }
    say_to(ctx, unit.guid, line(ctx.random()), 0);
    row.waves_sent += 1;
    if let Some(due) = repeat(row.waves_sent, now) {
        row.due_ms = due;
        ctx.db.game_creature_reaction().creature_guid().update(row);
    } else {
        forget(ctx, unit.guid);
        if let Some(boss) = eventai::scourge::nearby(ctx, unit, SAURFANG, 533)
            .first()
            .and_then(|&guid| ctx.db.game_world_entity().guid().find(guid))
            .filter(|u| {
                let at = crate::world::position(ctx, u);
                crate::terrain::zone_id_at(ctx, u.map_id, at.x, at.y) == Some(1377)
            })
        {
            forget(ctx, boss.guid);
            arm(ctx, &boss, u64::MAX);
        }
    }
}

pub(super) fn evade(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_creature_reaction().creature_guid().delete(guid) {
        say_to(ctx, guid, 11651, 0);
    }
}

#[test]
fn finster_announces_eleven_waves_fifteen_minutes_apart() {
    assert_eq!([0, 1, 2, 3].map(line), [11536, 11611, 11612, 11613]);
    assert_eq!(repeat(1, 60000), Some(960000));
    assert_eq!(repeat(10, 8160000), Some(9060000));
    assert_eq!(repeat(11, 9060000), None);
}

#[test]
fn destroyers_join_the_cenarion_hold_attack_with_four_minute_corpses() {
    let (entry, at) = attacker(0, 15, 15);
    assert_eq!(entry, 15744);
    assert_eq!((at.x, at.y), (-7067.77, 966.62));
    assert_eq!(at.lifetime_ms, 240000);
    assert!(matches!(at.despawn, SummonDespawn::CorpseTimed));
    for roll in 1..=5 {
        assert_eq!(attacker(roll, 0, 0).0, 15743);
    }
}
