//! boss_general_angerforge.cpp::UpdateAI and JustSummoned.
use super::{cast, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use crate::creatures::{
    eventai::mobility::{game_creature_ai_summon_origin, SummonDespawn},
    place_temporary_summon, SummonLocation,
};
use crate::WorldEntity;
use lyracore_shared::creature_spell_list::SlotTarget;
use spacetimedb::ReducerContext;
use std::rc::Rc;

pub(crate) const ENTRY: u32 = 9033;
pub(super) const ACTIONS: &[Action] = &[retry(
    15572,
    SlotTarget::Victim,
    (5000, 10000),
    (5000, 15000),
)];
const RESERVIST: u32 = 8901;
const MEDIC: u32 = 8894;

pub(crate) fn boss(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY && unit.map_id == 230 && unit.instance_id != 0
}

pub(super) fn update(
    named: Named,
    w: &mut impl SpellListSink,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let sunder = named.actions[0];
    let first = timers.ready_ms.len() != 2;
    if first {
        timers.ready_ms = vec![now + rolled(w, sunder.slot.initial_ms), 0];
    }
    if now > timers.ready_ms[0] && cast(w, caster, sunder, timers, now) {
        timers.ready_ms[0] = now + rolled(w, sunder.slot.repeat_ms);
    }

    // Only updates below 30% consume the alarm countdown. Equality leaves
    // zero for the next update, just like the script's timer < diff.
    let elapsed = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    if !crate::creatures::ai::hp_pct_below(named.health, named.max_health, 30) {
        return;
    }
    let remaining = &mut timers.ready_ms[1];
    if first || *remaining < elapsed {
        w.list_text(caster.guid, 5286);
        w.angerforge_alarm(caster.guid);
        *remaining = 180_000;
    } else {
        *remaining -= elapsed;
    }
}

#[allow(clippy::approx_constant)] // Preserve the script's literal spawn orientations.
fn wave() -> impl Iterator<Item = (u32, SummonLocation)> {
    [
        (RESERVIST, 716.8168, 23.03471, -45.34414, 3.159046),
        (RESERVIST, 719.8195, 25.4425, -45.32854, 3.193953),
        (RESERVIST, 720.0683, 22.93752, -45.3414, 3.159046),
        (RESERVIST, 719.9299, 19.80474, -45.35873, 3.106686),
        (RESERVIST, 724.4819, 25.27536, -45.31646, 3.193953),
        (RESERVIST, 724.4958, 22.62163, -45.32786, 3.159046),
        (RESERVIST, 724.7056, 19.89114, -45.33829, 3.124139),
        (RESERVIST, 728.701, 18.92765, -46.00228, 3.106686),
        (MEDIC, 728.5464, 21.52842, -45.8926, 3.141593),
        (MEDIC, 728.6478, 24.58055, -45.94735, 3.176499),
    ]
    .into_iter()
    .map(|(entry, x, y, z, orientation)| {
        (
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 30_000,
                despawn: SummonDespawn::TimedOrCorpse,
            },
        )
    })
}

pub(crate) fn summon(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = crate::pass::unit(ctx, guid) else {
        return;
    };
    for (entry, at) in wave() {
        if let Err(error) = place_temporary_summon(ctx, &unit, entry, at) {
            spacetimedb::log::warn!("Angerforge {guid} could not summon {entry}: {error}");
        }
    }
}

/// Static guards of the same entries have no summon origin, and never get one.
pub(crate) fn summoned(ctx: &ReducerContext, add: &WorldEntity) -> bool {
    let origins = ctx.db.game_creature_ai_summon_origin();
    matches!(add.entry, RESERVIST | MEDIC) && origins.creature_guid().find(add.guid).is_some()
}

pub(crate) fn leader(ctx: &ReducerContext, add: &WorldEntity) -> Option<Rc<WorldEntity>> {
    if add.map_id != 230 || add.instance_id == 0 || !matches!(add.entry, RESERVIST | MEDIC) {
        return None;
    }
    let origin = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(add.guid)?;
    crate::pass::unit(ctx, origin.summoner_guid)
        .filter(|unit| boss(unit) && !unit.dead && unit.instance_id == add.instance_id)
}

#[test]
fn alarm_calls_eight_reservists_then_two_medics_with_corpse_despawn() {
    for (i, (entry, at)) in wave().enumerate() {
        assert_eq!(entry, if i < 8 { RESERVIST } else { MEDIC });
        assert_eq!(at.lifetime_ms, 30_000);
        assert_eq!(at.despawn, SummonDespawn::TimedOrCorpse);
    }
    assert_eq!(wave().count(), 10);
}
