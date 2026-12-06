use spacetimedb::{table, ReducerContext, Table};

use crate::tables::game_creature_spline;
use crate::{game_world_entity, WorldEntity};
use lyracore_shared::opcodes::movement::{MSG_MOVE_FALL_LAND, MSG_MOVE_START_SWIM};

/// A Character a knock back threw. Its movement is excused from the pace check until it lands.
#[table(accessor = game_knock_back_flight)]
pub struct KnockBackFlight {
    #[primary_key]
    pub character_guid: u64,
    pub until_micros: i64,
}

crate::outside_table_catalog!(game_knock_back_flight);

crate::character_owned!(delete, fn sweep_delete_game_knock_back_flight(ctx, character_guid) {
    ctx.db
        .game_knock_back_flight()
        .character_guid()
        .delete(character_guid);
});
// A flight lasts seconds and belongs to the Shard whose spell threw the Character.
crate::character_owned!(not_transported, fn sweep_transfer_game_knock_back_flight());

// The fastest launch in the 5875 data rises at 50 yd/s and lands on flat ground about 5.2 s later.
const FLIGHT_MAX_MICROS: i64 = 10_000_000;

// vmangos `Spell::EffectKnockBack` removes Dream Fog Sleep so its target can be thrown.
const DREAM_FOG_SLEEP: u32 = 24778;

/// vmangos `Spell::EffectKnockBack` and `Unit::KnockBackFrom`, with speeds in tenths of a yard per
/// second. A Character's client throws it; vmangos moves no creature, which only loses its cast.
pub(crate) fn knock_back(
    ctx: &ReducerContext,
    source_guid: u64,
    target_guid: u64,
    horizontal_tenths: i32,
    vertical_tenths: i32,
) {
    let entities = ctx.db.game_world_entity();
    let Some(target) = entities.guid().find(target_guid) else {
        return;
    };
    if target.is_player() && crate::taxi::is_in_flight(ctx, target_guid) {
        return;
    }
    let sleep: Vec<_> = crate::spell::auras_on(ctx, target_guid)
        .filter(|aura| aura.spell_id == DREAM_FOG_SLEEP)
        .collect();
    if !sleep.is_empty() {
        crate::spell::shed_auras(ctx, sleep);
    }
    if crate::spell::is_movement_blocked(ctx, target_guid) || on_spline(ctx, &target) {
        return;
    }
    crate::spell::break_channel(ctx, target_guid);
    if !target.is_player() || !crate::native::has_world_session(ctx, target_guid) {
        return;
    }
    let source = entities.guid().find(source_guid);
    let angle = launch_angle(
        ctx,
        source.as_ref().filter(|s| s.guid != target_guid),
        &target,
    );
    crate::native::spell::knock_back(
        ctx,
        target_guid,
        (angle.cos(), angle.sin()),
        horizontal_tenths as f32 / 10.0,
        // vmangos `Unit::KnockBack` sends the 1.12 client the vertical speed negated.
        -(vertical_tenths as f32 / 10.0),
    );
    let flight = KnockBackFlight {
        character_guid: target_guid,
        until_micros: crate::time::now(ctx)
            .to_micros_since_unix_epoch()
            .saturating_add(FLIGHT_MAX_MICROS),
    };
    let flights = ctx.db.game_knock_back_flight();
    if flights.character_guid().find(target_guid).is_some() {
        flights.character_guid().update(flight);
    } else {
        flights.insert(flight);
    }
}

/// vmangos `WorldObject::GetAngle` from the source to the target; a unit that throws itself flies
/// backwards from its facing.
fn launch_angle(ctx: &ReducerContext, source: Option<&WorldEntity>, target: &WorldEntity) -> f32 {
    let to = crate::world::position(ctx, target);
    match source {
        Some(source) => {
            let from = crate::world::position(ctx, source);
            (to.y - from.y).atan2(to.x - from.x)
        }
        None => to.orientation + std::f32::consts::PI,
    }
}

// vmangos `Unit::KnockBack` leaves a unit alone while a server spline moves it.
fn on_spline(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    crate::world::leg_in_flight(unit, leg.as_ref(), crate::time::now_micros(ctx))
}

/// Whether a knock back threw the Character and it has not landed yet.
pub(crate) fn in_flight(ctx: &ReducerContext, character_guid: u64) -> bool {
    let flights = ctx.db.game_knock_back_flight();
    if flights.count() == 0 {
        return false;
    }
    let Some(flight) = flights.character_guid().find(character_guid) else {
        return false;
    };
    let flying = crate::time::now(ctx).to_micros_since_unix_epoch() < flight.until_micros;
    if !flying {
        flights.character_guid().delete(character_guid);
    }
    flying
}

/// vmangos `MovementAnticheat` ends a knock back at a landing or at the start of a swim.
pub(crate) fn landed(ctx: &ReducerContext, character_guid: u64, opcode: u16) {
    let flights = ctx.db.game_knock_back_flight();
    if matches!(u32::from(opcode), MSG_MOVE_FALL_LAND | MSG_MOVE_START_SWIM) && flights.count() != 0
    {
        flights.character_guid().delete(character_guid);
    }
}
