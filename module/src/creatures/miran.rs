//! Protecting the Shipment (loch_modan.cpp, npc_miran).
use super::{
    eventai::mobility::SummonDespawn,
    ignatz::{game_ignatz_escort, IgnatzEscort, Route},
    SummonLocation,
};
use crate::{encounter::dungeons::dialogue, WorldEntity};
use spacetimedb::ReducerContext;

pub(crate) const ENTRY: u32 = 1379;
pub(super) const QUEST: u32 = 309;
pub(super) const RAIDER: u32 = 2149;
const AMBUSH: u8 = 19;
const DELIVERY: u8 = 23;

// script_waypoint starts at 1. Miran waits at the delivery point before the final leg.
pub(super) const PATH: Route = &[
    ((-5751.12, -3441.01, 301.743), 0),
    ((-5738.58, -3485.14, 302.41), 0),
    ((-5721.62, -3507.85, 304.011), 0),
    ((-5710.21, -3527.97, 304.708), 0),
    ((-5706.92, -3542.89, 304.871), 0),
    ((-5701.53, -3551.24, 305.962), 0),
    ((-5699.53, -3555.69, 306.505), 0),
    ((-5690.56, -3571.98, 309.035), 0),
    ((-5678.61, -3587.17, 310.607), 0),
    ((-5677.05, -3594.35, 311.527), 0),
    ((-5674.39, -3605.19, 312.239), 0),
    ((-5674.45, -3614.39, 312.337), 0),
    ((-5673.05, -3630.56, 311.105), 0),
    ((-5680.34, -3645.44, 315.185), 0),
    ((-5684.46, -3650.05, 314.687), 0),
    ((-5693.9, -3674.14, 313.03), 0),
    ((-5701.43, -3712.54, 313.959), 0),
    ((-5698.79, -3720.88, 316.943), 0),
    ((-5699.95, -3733.63, 318.597), 0),
    ((-5698.61, -3754.74, 322.047), 0),
    ((-5688.68, -3769.0, 323.957), 0),
    ((-5688.14, -3782.65, 322.667), 0),
    ((-5699.23, -3792.65, 322.448), 30000),
    ((-5700.8, -3792.78, 322.588), 0),
];

fn escort(ctx: &ReducerContext, actor: u64) -> Option<IgnatzEscort> {
    ctx.db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .filter(|row| row.quest == QUEST && row.life == super::current_life_seq(ctx, actor))
}

pub(crate) fn escorting(ctx: &ReducerContext, actor: u64) -> bool {
    escort(ctx, actor).is_some()
}

fn ambush(ctx: &ReducerContext, unit: &WorldEntity) -> u8 {
    dialogue::say_by_guid(ctx, unit.guid, 510);
    let mut count = 0;
    for (x, y, z, orientation) in [
        (-5691.93, -3745.91, 319.159, 2.21),
        (-5706.98, -3745.39, 318.728, 1.04),
    ] {
        let location = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 25_000,
            despawn: SummonDespawn::TimedOrDead,
        };
        let guid = match super::place_temporary_summon(ctx, unit, RAIDER, location) {
            Ok(guid) => guid,
            Err(error) => {
                spacetimedb::log::warn!("Miran's raider: {error}");
                continue;
            }
        };
        if count == 0 {
            dialogue::say_by_guid(ctx, guid, 1936);
        }
        count += 1;
        crate::combat::arm_creature_engagement(ctx, guid, unit.guid, false);
    }
    count
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort) {
    // The scheduler has advanced next, so it now equals the one-based point just reached.
    match row.next {
        AMBUSH => row.remaining_summons = ambush(ctx, unit),
        DELIVERY => {
            dialogue::say_by_guid(ctx, unit.guid, 498);
            crate::quest::group_event_happened(ctx, row.player, unit, QUEST);
        }
        _ => {}
    }
}

// Only deaths count. A raider timing out must never earn the victory line.
pub(super) fn raider_died(ctx: &ReducerContext, actor: u64) {
    let Some(mut row) = escort(ctx, actor).filter(|row| row.remaining_summons > 0) else {
        return;
    };
    row.remaining_summons -= 1;
    if row.remaining_summons == 0 {
        dialogue::say_by_guid(ctx, actor, 511);
    }
    ctx.db.game_ignatz_escort().scheduled_id().update(row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miran_waits_after_delivery_before_walking_the_last_leg() {
        assert_eq!(PATH.len(), 24);
        assert_eq!(
            PATH[usize::from(AMBUSH - 1)],
            ((-5699.95, -3733.63, 318.597), 0)
        );
        assert_eq!(
            PATH[usize::from(DELIVERY - 1)],
            ((-5699.23, -3792.65, 322.448), 30_000)
        );
        assert_eq!(
            PATH[usize::from(DELIVERY)],
            ((-5700.8, -3792.78, 322.588), 0)
        );
    }
}
