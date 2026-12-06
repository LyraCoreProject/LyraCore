use spacetimedb::{table, ReducerContext, Table};

use crate::tables::game_creature_spline;
use crate::{game_melee_attack, game_world_entity, WorldEntity};
use lyracore_shared::movement_flags::ROOT;
use lyracore_shared::opcodes::movement::{MSG_MOVE_FALL_LAND, MSG_MOVE_START_SWIM};

/// A Character a knock back threw. Its movement is excused from the speed check until it lands.
#[table(accessor = game_knock_back_flight)]
pub struct KnockBackFlight {
    #[primary_key]
    pub character_guid: u64,
    pub until_micros: i64,
    /// How long the throw rises before it falls: its vertical speed over gravity.
    pub climb_ms: u32,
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

// A bound for a flight whose landing never arrives. The fastest launch in the 5875 data rises at
// 50 yd/s and lands on flat ground about 5.2 s later.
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
    // vmangos `Unit::KnockBackFrom` refuses only a stunned or rooted unit.
    if crate::spell::is_stunned(ctx, target_guid)
        || crate::spell::is_rooted(ctx, target_guid)
        || on_spline(ctx, &target)
    {
        return;
    }
    // vmangos `Unit::InterruptNonMeleeSpells(false)`: the cast, the channel and Auto Shot or a wand.
    crate::spell::break_channel(ctx, target_guid);
    let repeating = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(target_guid)
        .is_some_and(|attack| attack.ranged_spell_id != 0);
    if repeating {
        crate::MeleeAttack::end_auto_repeat(ctx, target_guid);
    }
    if !target.is_player() || !crate::native::has_world_session(ctx, target_guid) {
        return;
    }
    let source = entities.guid().find(source_guid);
    let angle = launch_angle(
        ctx,
        source.as_ref().filter(|s| s.guid != target_guid),
        &target,
    );
    // vmangos `Spell::EffectKnockBack` divides the vertical speed as integers.
    let vertical_speed = (vertical_tenths / 10) as f32;
    crate::native::spell::knock_back(
        ctx,
        target_guid,
        (angle.cos(), angle.sin()),
        horizontal_tenths as f32 / 10.0,
        // vmangos `Unit::KnockBack` sends the 1.12 client the vertical speed negated.
        -vertical_speed,
    );
    let flight = KnockBackFlight {
        character_guid: target_guid,
        until_micros: crate::time::now(ctx)
            .to_micros_since_unix_epoch()
            .saturating_add(FLIGHT_MAX_MICROS),
        climb_ms: (vertical_speed.max(0.0) / crate::world::GRAVITY_YD_PER_S2 * 1000.0) as u32,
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
    flight(ctx, character_guid).is_some()
}

/// The part of a landing's fall time that falls: vmangos measures a fall from its highest point,
/// and the client counts a knock back's fall time from the launch.
pub(crate) fn falling_ms(ctx: &ReducerContext, character_guid: u64, fall_time_ms: u32) -> u32 {
    let climb_ms = flight(ctx, character_guid).map_or(0, |flight| flight.climb_ms);
    fall_time_ms.saturating_sub(climb_ms)
}

fn flight(ctx: &ReducerContext, character_guid: u64) -> Option<KnockBackFlight> {
    let flights = ctx.db.game_knock_back_flight();
    if flights.count() == 0 {
        return None;
    }
    let flight = flights.character_guid().find(character_guid)?;
    if crate::time::now(ctx).to_micros_since_unix_epoch() < flight.until_micros {
        Some(flight)
    } else {
        flights.character_guid().delete(character_guid);
        None
    }
}

/// vmangos `MovementAnticheat` ends a knock back at a landing, at the start of a swim, or when the
/// client reports itself rooted.
pub(crate) fn landed(ctx: &ReducerContext, character_guid: u64, opcode: u16, flags: u32) {
    let flights = ctx.db.game_knock_back_flight();
    let ends =
        matches!(u32::from(opcode), MSG_MOVE_FALL_LAND | MSG_MOVE_START_SWIM) || flags & ROOT != 0;
    if ends && flights.count() != 0 {
        flights.character_guid().delete(character_guid);
    }
}
