//! boss_faerlina.cpp. Widow’s Embrace postpones Enrage but never shortens its cooldown.
use super::*;

pub(super) const BOSS: u32 = 15953;
pub(super) const EMBRACE: u32 = 28732;
const ENRAGE: u32 = 28798;
const VOLLEY: u32 = 28796;

fn postpone(due: u64, now: u64) -> u64 {
    due.max(now + 30001)
}

pub(super) fn embrace(ctx: &ReducerContext, guid: u64) {
    spell::strip_spell_auras(ctx, guid, &[ENRAGE]);
    let rows = ctx.db.game_creature_reaction();
    if let Some(mut row) = rows.creature_guid().find(guid) {
        row.due_ms = postpone(row.due_ms, time::now_ms(ctx));
        rows.creature_guid().update(row);
    }
}

fn volley(due: u64, now: u64, embraced: bool, cast: impl FnOnce() -> Option<u64>) -> u64 {
    if now < due {
        due
    } else if embraced {
        now + 2501
    } else {
        cast().map_or(due, |delay| now + delay + 1)
    }
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    unit: &WorldEntity,
    victim: u64,
    now: u64,
) {
    let old = (row.due_ms, row.volley_ms, row.rain_ms);
    if now < row.due_ms.min(row.volley_ms).min(row.rain_ms) {
        return;
    }
    let embraced = spell::has_aura(ctx, unit.guid, EMBRACE);
    row.volley_ms = volley(row.volley_ms, now, embraced, || {
        direct(ctx, unit, VOLLEY, victim).then(|| 10000 + ctx.random::<u64>() % 2001)
    });
    if now >= row.rain_ms {
        let targets = crate::threat::ranked(ctx, unit.guid);
        if !targets.is_empty() {
            let target = targets[ctx.random::<u32>() as usize % targets.len()].0;
            if direct(ctx, unit, 28794, target) {
                row.rain_ms = now + 8001 + ctx.random::<u64>() % 4001;
            }
        }
    }
    if now >= row.due_ms && !embraced && direct(ctx, unit, ENRAGE, unit.guid) {
        row.due_ms = now + 60001;
        crate::creatures::ignatz::say_to(ctx, unit.guid, 12857 + ctx.random::<u32>() % 3, 0);
    }
    let rows = ctx.db.game_creature_reaction();
    if old != (row.due_ms, row.volley_ms, row.rain_ms)
        && rows.creature_guid().find(unit.guid).is_some()
    {
        rows.creature_guid().update(row);
    }
}

#[test]
fn embrace_floors_enrage_at_thirty_seconds_and_rechecks_volley_after_two_and_a_half() {
    assert_eq!(postpone(60001, 1000), 60001);
    assert_eq!(postpone(60001, 55000), 85001);
    assert_eq!(volley(8001, 8000, false, || panic!()), 8001);
    assert_eq!(volley(8001, 8001, true, || panic!()), 10502);
    assert_eq!(volley(10502, 10502, false, || None), 10502);
    assert_eq!(volley(10502, 10600, false, || Some(10000)), 20601);
}
