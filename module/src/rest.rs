use spacetimedb::{table, ReducerContext, Table, Timestamp};

use crate::world::WorldEntity;
use crate::{
    game_area, game_area_trigger, game_character, game_tavern_area_trigger, game_world_entity,
    GameArea,
};
use lyracore_shared::{constants::player_flags, packing};

pub(crate) fn rest_state_after_bonus(previous: u8, bonus: u32, level: u8) -> u8 {
    if u32::from(level) >= crate::xp::LEVEL_CAP || bonus <= 1 {
        packing::REST_STATE_NORMAL
    } else if bonus > 10 || previous == packing::REST_STATE_RESTED {
        packing::REST_STATE_RESTED
    } else {
        packing::REST_STATE_NORMAL
    }
}

pub(crate) fn set_rest_state_byte(mover: &mut WorldEntity, rest_state: u8) {
    mover.player_bytes_2 = (mover.player_bytes_2 & 0x00FF_FFFF) | ((rest_state as u32) << 24);
}

/// vmangos `Player::UpdateZone`: a capital that does not enforce PvP on the Character rests it.
fn is_rest_city(zone: &GameArea, pvp_enforced: bool) -> bool {
    zone.flags & crate::pvp::AREA_FLAG_CAPITAL != 0 && !pvp_enforced
}

/// A taxi flyer enters no tavern.
fn in_tavern(ctx: &ReducerContext, mover: &WorldEntity) -> bool {
    !mover.is_flying()
        && ctx.db.game_tavern_area_trigger().iter().any(|tavern| {
            ctx.db
                .game_area_trigger()
                .id()
                .find(tavern.trigger_id)
                .is_some_and(|trigger| {
                    trigger.map_id == mover.map_id
                        && crate::areatrigger::AreaTriggerVolume::of(&trigger).contains(
                            [trigger.x, trigger.y, trigger.z],
                            {
                                let at = crate::world::position(ctx, mover);
                                [at.x, at.y, at.z]
                            },
                        )
                })
        })
}

#[table(accessor = game_rest_state_event, public)]
pub struct RestStateEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub player_bytes_2: u32,
    pub created_at: Timestamp,
}

crate::character_owned!(delete, fn sweep_delete_game_rest_state_event(ctx, character_guid) {
    let ev = ctx.db.game_rest_state_event();
    for r in ev.iter().filter(|r| r.character_guid == character_guid).collect::<Vec<_>>() {
        ev.id().delete(r.id);
    }
});
crate::character_owned!(not_transported, fn sweep_transfer_game_rest_state_event());

/// Settles a Character on the ground at `area`: a tavern or a rest city rests it, and an arena area
/// makes it FFA PvP.
pub(crate) fn check_rest_state(
    ctx: &ReducerContext,
    mover: &mut WorldEntity,
    area: Option<&GameArea>,
) {
    let zone = area.and_then(|area| ctx.db.game_area().id().find(crate::terrain::zone_of(area)));
    let pvp_enforced = crate::pvp::update_zone(ctx, mover, zone.as_ref());
    let resting =
        in_tavern(ctx, mover) || zone.is_some_and(|zone| is_rest_city(&zone, pvp_enforced));
    set_resting(ctx, mover, resting);
    crate::pvp::update_area(ctx, mover, area);
}

/// vmangos keeps a flyer's tavern rest until landing, unless a rest city replaces it.
pub(crate) fn check_flight_rest_state(
    ctx: &ReducerContext,
    mover: &mut WorldEntity,
    area: &GameArea,
    left_zone_id: u32,
) {
    let zone_id = crate::terrain::zone_of(area);
    let zone = ctx.db.game_area().id().find(zone_id);
    let pvp_enforced = crate::pvp::update_zone(ctx, mover, zone.as_ref());
    let in_city = zone.is_some_and(|zone| is_rest_city(&zone, pvp_enforced));
    let left_a_rest_city = || {
        zone_id != left_zone_id
            && ctx
                .db
                .game_area()
                .id()
                .find(left_zone_id)
                .is_some_and(|left| {
                    is_rest_city(&left, crate::pvp::in_enforced_zone(ctx, mover, &left))
                })
    };
    // Outside a rest city, a rest the flyer did not just carry out of one is a tavern's.
    let resting = in_city || (mover.resting && !left_a_rest_city());
    set_resting(ctx, mover, resting);
    crate::pvp::update_area(ctx, mover, Some(area));
}

/// vmangos `HandleAreaTriggerOpcode`: a tavern's AreaTrigger rests the Character at once and does
/// nothing else. Returns whether `trigger_id` is one.
pub(crate) fn enter_tavern(ctx: &ReducerContext, character_guid: u64, trigger_id: u32) -> bool {
    let taverns = ctx.db.game_tavern_area_trigger();
    if taverns.trigger_id().find(trigger_id).is_none() {
        return false;
    }
    if let Some(mut entity) = ctx.db.game_world_entity().guid().find(character_guid) {
        set_resting(ctx, &mut entity, true);
        if crate::pvp::is_ffa_realm(ctx) {
            entity.player_flags &= !player_flags::FFA_PVP;
        }
        entity.update(ctx);
    }
    true
}

fn set_resting(ctx: &ReducerContext, mover: &mut WorldEntity, now_resting: bool) {
    if now_resting {
        mover.player_flags |= player_flags::RESTING;
    } else {
        mover.player_flags &= !player_flags::RESTING;
    }
    if now_resting == mover.resting {
        return;
    }
    mover.resting = now_resting;

    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let chars = ctx.db.game_character();
    if let Some(mut c) = chars.guid().find(mover.guid) {
        c.resting = now_resting;
        if now_resting {
            c.rested_since_micros = now as u64;
        } else {
            let elapsed = (now as u64).saturating_sub(c.rested_since_micros);
            c.rested_xp = crate::xp::rest_accrue_live(c.rested_xp, elapsed, mover.level);
            c.rested_since_micros = 0;
        }
        c.rest_state = rest_state_after_bonus(c.rest_state, c.rested_xp, mover.level as u8);
        set_rest_state_byte(mover, c.rest_state);
        chars.guid().update(c);
    }
}

pub(crate) fn materialize_on_logout(c: &mut crate::character::Character, now_micros: i64) {
    if c.rested_since_micros == 0 {
        return;
    }
    let elapsed = (now_micros as u64).saturating_sub(c.rested_since_micros);
    c.rested_xp = crate::xp::rest_accrue_live(c.rested_xp, elapsed, c.level as u32);
    c.rest_state = rest_state_after_bonus(c.rest_state, c.rested_xp, c.level);
    c.rested_since_micros = 0;
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
#[expect(
    clippy::disallowed_fields,
    reason = "a debug reducer stands the unit at a point"
)]
pub fn debug_check_rest_at(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    x: f32,
    y: f32,
) -> Result<(), String> {
    let mut e = crate::helpers::live_entity(ctx, guid)?;
    e.map_id = map_id;
    e.x = x;
    e.y = y;
    let area = crate::terrain::area_at(ctx, e.map_id, e.x, e.y);
    check_rest_state(ctx, &mut e, area.as_ref());
    e.update(ctx);
    Ok(())
}

crate::game_tick_pass!(fn rested_accrue_pass(ctx) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    const QUANTUM_MICROS: i64 = 30_000_000;
    const TICK_MICROS: i64 = 500_000;
    if now.rem_euclid(QUANTUM_MICROS) >= TICK_MICROS {
        return;
    }
    let chars = ctx.db.game_character();
    let resting: Vec<crate::character::Character> = chars
        .iter()
        .filter(|c| c.resting && c.rested_since_micros > 0)
        .filter(|c| !crate::transfer::is_in_transit(ctx, c.guid))
        .collect();
    for mut c in resting {
        let Some(mut entity) = ctx.db.game_world_entity().guid().find(c.guid) else {
            continue;
        };
        let elapsed = (now as u64).saturating_sub(c.rested_since_micros);
        let grown = crate::xp::rest_accrue_live(c.rested_xp, elapsed, entity.level);
        if grown > c.rested_xp {
            c.rested_xp = grown;
            c.rested_since_micros = now as u64;
            let previous = c.rest_state;
            c.rest_state = rest_state_after_bonus(previous, grown, entity.level as u8);
            if c.rest_state != previous {
                set_rest_state_byte(&mut entity, c.rest_state);
                entity.update(ctx);
            }
            chars.guid().update(c);
        }
    }
});

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_rest_state_event, crate::EVENT_TTL_MICROS);
}

#[cfg(test)]
mod tests {
    use super::rest_state_after_bonus;
    use lyracore_shared::packing::{REST_STATE_NORMAL, REST_STATE_RESTED};

    #[test]
    fn rest_state_follows_bonus_thresholds_and_holds_between_them() {
        assert_eq!(
            rest_state_after_bonus(REST_STATE_NORMAL, 11, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 10, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 2, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 1, 1),
            REST_STATE_NORMAL
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_NORMAL, 10, 1),
            REST_STATE_NORMAL
        );
        assert_eq!(rest_state_after_bonus(0, 5, 1), REST_STATE_NORMAL);
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 100, 60),
            REST_STATE_NORMAL
        );
    }
}
