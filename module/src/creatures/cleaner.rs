//! vmangos npc_the_cleanerAI, src/scripts/world/npcs_special.cpp:941–986.
use super::{
    despawn_creature_entity, eventai::mobility::SummonDespawn, place_temporary_summon,
    SummonLocation, TickScope,
};
use crate::{combat, game_threat, game_world_entity, spell, threat, time, world, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

pub(super) const ENTRY: u32 = 14503;
const IMMUNITY: u32 = 29230;
const SAY_AGGRO: u32 = 9726;

#[table(
    accessor = game_cleaner,
    name = "volatile_game_cleaner",
    index(accessor = by_deadline, btree(columns = [deadline_ms]))
)]
pub struct Cleaner {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub deadline_ms: u64,
}
crate::outside_table_catalog!(game_cleaner);

impl Cleaner {
    fn reset(
        unit: &WorldEntity,
        now: u64,
        evading: bool,
        trigger: impl FnOnce(u64, u32, u8, u64),
    ) -> Option<Self> {
        // ScriptedAI::EnterEvadeMode calls Reset before ForcedDespawn.
        trigger(unit.guid, IMMUNITY, unit.level as u8, unit.guid);
        (!evading).then_some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            deadline_ms: now + 3000,
        })
    }

    // UpdateAI uses timer < diff. A nonempty list never rearms the timer.
    fn due(now: u64) -> std::ops::RangeTo<u64> {
        ..now
    }
}

/// DemonDespawn of an epic Hunter demon: he comes for everyone on the threat lists of `hated`.
pub(super) fn call(ctx: &ReducerContext, demon: &WorldEntity, hated: &[u64]) {
    let at = world::position(ctx, demon);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: 0.,
        lifetime_ms: 1_200_000,
        despawn: SummonDespawn::TimedOrDead,
    };
    let Ok(cleaner) = place_temporary_summon(ctx, demon, ENTRY, location) else {
        return;
    };
    for &creature in hated {
        for reference in ctx.db.game_threat().by_creature().filter(creature) {
            let target = reference.source_guid;
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .is_some_and(|u| !u.dead)
            {
                threat::engage_without_threat(ctx, cleaner, target);
                combat::arm_creature_engagement(ctx, cleaner, target, false);
            }
        }
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: WorldEntity) {
    crate::encounter::dungeons::dialogue::say(ctx, unit, SAY_AGGRO);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity, evading: bool) {
    let timer = Cleaner::reset(
        unit,
        time::now_ms(ctx),
        evading,
        |caster, spell, level, target| {
            let _ = spell::cast_triggered(ctx, caster, spell, level, target);
        },
    );
    if let Some(timer) = timer {
        forget(ctx, unit.guid);
        ctx.db.game_cleaner().insert(timer);
    } else {
        despawn_creature_entity(ctx, unit.guid);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_cleaner().creature_guid().delete(guid);
}

// A zero-threat reference counts even with no current victim.
fn empty_threat<T>(mut references: impl Iterator<Item = T>) -> bool {
    references.next().is_none()
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let due: Vec<_> = ctx
        .db
        .game_cleaner()
        .by_deadline()
        .filter(Cleaner::due(time::now_ms(ctx)))
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .map(|row| row.creature_guid)
        .collect();
    for guid in due {
        if !ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| unit.entry == ENTRY && !unit.dead)
        {
            forget(ctx, guid);
            continue;
        }
        if empty_threat(ctx.db.game_threat().by_creature().filter(guid)) {
            despawn_creature_entity(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threat_checks_start_strictly_after_three_seconds_and_stay_due() {
        let unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        let row = Cleaner::reset(&unit, 500, false, |_, _, _, _| {}).unwrap();
        assert!(!Cleaner::due(3500).contains(&row.deadline_ms));
        assert!(Cleaner::due(3501).contains(&row.deadline_ms));
        assert!(Cleaner::due(3502).contains(&row.deadline_ms));
    }

    #[test]
    fn a_zero_threat_reference_keeps_the_cleaner_alive_until_it_is_removed() {
        let mut threat = vec![0i64];
        assert!(!empty_threat(threat.iter()));
        threat.clear();
        assert!(empty_threat(threat.iter()));
    }

    #[test]
    fn both_resets_trigger_immunity_on_self_but_evade_despawns_immediately() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.level = 63;
        for evading in [false, true] {
            let mut cast = None;
            let timer = Cleaner::reset(&unit, 2500, evading, |caster, spell, level, target| {
                cast = Some((caster, spell, level, target));
            });
            assert_eq!(cast, Some((7, 29230, 63, 7)));
            assert_eq!(timer.map(|row| row.deadline_ms), (!evading).then_some(5500));
        }
    }
}
