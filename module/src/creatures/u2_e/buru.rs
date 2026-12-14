//! boss_buru.cpp. The second wave follows the 200 ms and 5 s transformation steps.
use super::*;
use crate::creatures::{eventai, place_temporary_summon, ruins, SummonLocation};

pub(super) const BOSS: u32 = 15370;

fn hatchlings() -> [SummonLocation; 3] {
    [
        (-9312., 1281., -62.),
        (-9268., 1249., -62.),
        (-9263., 1292., -63.),
    ]
    .map(ruins::hatchling)
}

fn transition(health: u32, max: u32, due: u64, now: u64) -> u64 {
    if due == 0 && u64::from(health) * 5 < u64::from(max) {
        now + 5200
    } else if due != 0 && now >= due {
        u64::MAX
    } else {
        due
    }
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    unit: &WorldEntity,
    now: u64,
) {
    let next = transition(unit.health, unit.max_health, row.due_ms, now);
    if next == row.due_ms {
        return;
    }
    row.due_ms = next;
    ctx.db.game_creature_reaction().creature_guid().update(row);
    if next == u64::MAX {
        for at in hatchlings() {
            if let Ok(guid) = place_temporary_summon(ctx, unit, 15521, at) {
                eventai::start_zone_combat(ctx, guid);
            }
        }
    }
}

#[test]
fn buru_hatches_three_timed_adds_once_after_falling_below_twenty_percent() {
    assert_eq!(transition(20, 100, 0, 100), 0);
    let due = transition(19, 100, 0, 100);
    assert_eq!(due, 5300);
    assert_eq!(transition(22, 100, due, 5299), due);
    assert_eq!(transition(22, 100, due, 5300), u64::MAX);
    assert_eq!(transition(15, 100, u64::MAX, 5400), u64::MAX);
    let adds = hatchlings();
    assert_eq!(adds.map(|a| a.x), [-9312., -9268., -9263.]);
    assert!(hatchlings().iter().all(|a| a.lifetime_ms == 30000
        && matches!(
            a.despawn,
            eventai::mobility::SummonDespawn::TimedOutOfCombat
        )));
}
